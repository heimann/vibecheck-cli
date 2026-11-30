//! `vibecheck-runtime check [--keys file] [--defs file] [--json] <evidence.json>...`
//! `vibecheck-runtime records --commit <rev> --out <dir> [--environment env] <evidence.json>...`
//!
//! Exit 0: no claim contradicted and every file accepted. 1: a claim was
//! contradicted, or a file was refused or inconsistent. 2: usage, a bad
//! claims file, or a git error.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use vibecheck_core::claims::{self as defs, CLAIMS_FILE};
use vibecheck_core::keys::{decode_signing_key, SIGNING_KEY_FILE};
use vibecheck_runtime::claims::{ClaimsFile, KEYS_FILE, LEGACY_FILE};
use vibecheck_runtime::judge::{self, PRODUCTION};
use vibecheck_runtime::limits::{
    MAX_CLAIMS_FILE_BYTES, MAX_EVIDENCE_FILES, MAX_EVIDENCE_FILE_BYTES,
};
use vibecheck_runtime::record::{self, Source, Subject};
use vibecheck_runtime::{evidence, render};

const USAGE: &str = "usage:
  vibecheck-runtime check [--keys runtime-keys.toml] [--defs claims.toml] [--pin env=<base64 key>]... [--json] <evidence.json>...
  vibecheck-runtime records --commit <rev> --out <dir> [--environment production] [--pin env=<base64 key>]... <evidence.json>...";

fn main() {
    let code = match run(std::env::args().skip(1).collect()) {
        Ok((code, out)) => {
            print!("{out}");
            code
        }
        Err(e) => {
            eprintln!("vibecheck-runtime: {e}\n{USAGE}");
            2
        }
    };
    std::process::exit(code);
}

#[derive(Default)]
struct Args {
    claims: Option<PathBuf>,
    defs: Option<PathBuf>,
    json: bool,
    commit: Option<String>,
    out: Option<PathBuf>,
    environment: Option<String>,
    pins: Vec<String>,
    files: Vec<PathBuf>,
}

fn run(args: Vec<String>) -> Result<(i32, String), String> {
    let (cmd, rest) = args.split_first().ok_or("missing command")?;
    let a = parse(rest)?;
    if a.files.is_empty() || a.files.len() > MAX_EVIDENCE_FILES {
        return Err(format!("give 1 to {MAX_EVIDENCE_FILES} evidence files"));
    }
    let mut evidence = Vec::new();
    for f in &a.files {
        evidence.push((f.display().to_string(), read(f, MAX_EVIDENCE_FILE_BYTES)?));
    }
    match cmd.as_str() {
        "check" => check(&a, &evidence),
        "records" => records(&a, &evidence),
        other => Err(format!("unknown command {other:?}")),
    }
}

fn parse(rest: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--keys" => a.claims = Some(value()?.into()),
            "--defs" => a.defs = Some(value()?.into()),
            "--commit" => a.commit = Some(value()?),
            "--out" => a.out = Some(value()?.into()),
            "--environment" => a.environment = Some(value()?),
            "--pin" => a.pins.push(value()?),
            "--json" => a.json = true,
            flag if flag.starts_with('-') => return Err(format!("unexpected flag {flag:?}")),
            path => a.files.push(PathBuf::from(path)),
        }
    }
    Ok(a)
}

fn load(
    runtime: &[u8],
    defined: &[u8],
    pins: &[String],
) -> Result<(ClaimsFile, Vec<defs::Claim>), String> {
    let defined = defs::parse(defined)?;
    let text = std::str::from_utf8(runtime).map_err(|_| format!("{KEYS_FILE} is not UTF-8"))?;
    Ok((ClaimsFile::parse_pinned(text, &defined, pins)?, defined))
}

fn check(a: &Args, evidence: &[(String, Vec<u8>)]) -> Result<(i32, String), String> {
    let keys = match a.claims.as_deref() {
        Some(p) => p,
        None if Path::new(KEYS_FILE).exists() => Path::new(KEYS_FILE),
        None => Path::new(LEGACY_FILE),
    };
    let runtime = read(keys, MAX_CLAIMS_FILE_BYTES)?;
    let defined = read(
        a.defs.as_deref().unwrap_or(Path::new(CLAIMS_FILE)),
        MAX_CLAIMS_FILE_BYTES,
    )?;
    let (claims, _) = load(&runtime, &defined, &a.pins)?;
    let report = judge::judge(&claims, evidence);
    let out = if a.json {
        render::json(&report)? + "\n"
    } else {
        render::text(&report)
    };
    Ok((i32::from(!report.clean()), out))
}

fn records(a: &Args, evidence: &[(String, Vec<u8>)]) -> Result<(i32, String), String> {
    let rev = a.commit.as_deref().ok_or("records needs --commit")?;
    let out_dir = a.out.as_deref().ok_or("records needs --out")?;
    let env = a.environment.as_deref().unwrap_or(PRODUCTION);
    let commit = git(&["rev-parse", "--verify", &format!("{rev}^{{commit}}")])?;
    let commit = String::from_utf8_lossy(&commit).trim().to_string();
    // Both files come from the commit, so a working copy cannot change them.
    let runtime = git(&["show", &format!("{commit}:{KEYS_FILE}")])
        .or_else(|_| git(&["show", &format!("{commit}:{LEGACY_FILE}")]))?;
    let defined_bytes = git(&["show", &format!("{commit}:{CLAIMS_FILE}")])?;
    let (claims, defined) = load(&runtime, &defined_bytes, &a.pins)?;
    let tree = defs::parse_ls_tree(&git(&["ls-tree", "-r", "-z", "--full-tree", &commit])?)?;
    let tree_hash = attested_tree(&commit)?;
    let repo = self_reported_repo();
    let include =
        |o: &evidence::Observation| o.environment == env && o.release == commit && !o.source_dirty;
    let report = judge::judge_where(&claims, evidence, &include);
    let sources = sources(&claims, evidence);
    let mut out = render::text(&report);
    let now = now_ms()?;
    let key = signing_key()?;
    for result in &report.claims {
        let d = defined
            .iter()
            .find(|d| d.id == result.id)
            .ok_or("claim vanished")?;
        let subject = Subject {
            repo: &repo,
            commit: &commit,
            tree_hash: &tree_hash,
            deps_sha256: &defs::deps_sha256(d, &tree),
            environment: env,
            tool: concat!("vibecheck-runtime ", env!("CARGO_PKG_VERSION")),
        };
        match record::build(d, result, &subject, &sources, now, &key) {
            Ok(bytes) => {
                let dir = out_dir.join(&result.id).join(record::record_sha256(&bytes));
                write_record(&dir, &bytes, &sources, evidence)?;
                out.push_str(&format!("wrote {}\n", dir.join("record.json").display()));
            }
            Err(why) => out.push_str(&format!("no record for {}: {why}\n", result.id)),
        }
    }
    Ok((i32::from(!report.clean()), out))
}

/// This machine's vibecheck key, the one `vibecheck verify` signs with.
fn signing_key() -> Result<ed25519_dalek::SigningKey, String> {
    let dir = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(x) if !x.is_empty() => PathBuf::from(x).join("vibecheck"),
        _ => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?)
            .join(".config/vibecheck"),
    };
    let path = dir.join(SIGNING_KEY_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "cannot read {} ({e}); run `vibecheck init` first",
            path.display()
        )
    })?;
    decode_signing_key(&text)
}

fn sources(claims: &ClaimsFile, evidence: &[(String, Vec<u8>)]) -> Vec<Source> {
    evidence
        .iter()
        .enumerate()
        .filter_map(|(i, (_, bytes))| {
            let v = evidence::verify(claims, bytes).ok()?;
            Some(Source {
                log_path: format!("logs/app-{i}.json"),
                sha256: evidence::file_id(bytes),
                key_id: v.key_id,
            })
        })
        .collect()
}

fn write_record(
    dir: &Path,
    bytes: &[u8],
    sources: &[Source],
    evidence: &[(String, Vec<u8>)],
) -> Result<(), String> {
    let e = |e: std::io::Error| format!("{}: {e}", dir.display());
    std::fs::create_dir_all(dir.join("logs")).map_err(e)?;
    for s in sources {
        let i: usize = s
            .log_path
            .trim_start_matches("logs/app-")
            .trim_end_matches(".json")
            .parse()
            .map_err(|_| "bad log path")?;
        std::fs::write(dir.join(&s.log_path), &evidence[i].1).map_err(e)?;
    }
    let tmp = dir.join(".record.json.tmp");
    std::fs::write(&tmp, bytes).map_err(e)?;
    std::fs::rename(&tmp, dir.join("record.json")).map_err(e)
}

/// The commit's tree without its top-level `.vibecheck`, as bundles attest it.
fn attested_tree(commit: &str) -> Result<String, String> {
    let top = git(&["ls-tree", "-z", commit])?;
    let kept: Vec<u8> = top
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty() && !r.ends_with(b"\t.vibecheck"))
        .flat_map(|r| r.iter().copied().chain([0]))
        .collect();
    let mut child = Command::new("git")
        .args(["mktree", "-z"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("git mktree: {e}"))?;
    child
        .stdin
        .take()
        .ok_or("git mktree: no stdin")?
        .write_all(&kept)
        .map_err(|e| format!("git mktree: {e}"))?;
    let out = child
        .wait_with_output()
        .map_err(|e| format!("git mktree: {e}"))?;
    if !out.status.success() {
        return Err("git mktree failed".into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// `origin`'s URL with any credentials removed.
fn self_reported_repo() -> String {
    let url = git(&["remote", "get-url", "origin"]).unwrap_or_default();
    let url = String::from_utf8_lossy(&url).trim().to_string();
    match url.split_once("://") {
        Some((scheme, rest)) => {
            let host = rest.split_once('@').map_or(rest, |(_, h)| h);
            format!("{scheme}://{host}")
        }
        None => url,
    }
}

fn git(args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .args(args)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

fn now_ms() -> Result<u64, String> {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "clock before 1970")?;
    u64::try_from(d.as_millis()).map_err(|_| "clock out of range".into())
}

fn read(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > max {
        return Err(format!("{} is larger than {max} bytes", path.display()));
    }
    Ok(bytes)
}
