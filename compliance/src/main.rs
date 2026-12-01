//! `vibecheck-audit`: exports a repository's vibecheck evidence for a range of
//! commits as an audit pack that a third party can check offline.

mod collect;
mod controls;
mod git;
mod limits;
mod pack;
mod records;
mod report;
mod statements;

use std::path::PathBuf;

use vibecheck_core::keys::{decode_signing_key, encode_public_key, parse_trusted_keys, Trust};
use vibecheck_core::limits::MAX_KEY_FILE_BYTES;
use vibecheck_core::time::rfc3339_utc;

const USAGE: &str = "usage:
  vibecheck-audit export --base <ref> --out <dir> [--head <ref>] [--key <file>] [--trusted-key <file>]... [--ledger-key <file>]... [--at <RFC 3339>]

Writes an audit pack for the commits in base..head. Check it with `python3 <dir>/verify.py <dir>`.
--key is a vibecheck signing key file (default ~/.config/vibecheck/signing_key); it signs the pack.
--trusted-key pins the keys allowed to have signed the evidence (strict mode).
--ledger-key pins ledger keys; a run counts as countersigned only with a valid receipt from one.
With no --ledger-key, the team server key vibecheck login saved (~/.config/vibecheck/ledger_keys) is pinned.
";

struct Args {
    base: String,
    head: String,
    out: PathBuf,
    key: Option<PathBuf>,
    trusted: Vec<PathBuf>,
    ledger: Vec<PathBuf>,
    at: Option<String>,
}

fn parse(argv: &[String]) -> Result<Args, String> {
    let mut it = argv.iter();
    if it.next().map(String::as_str) != Some("export") {
        return Err("the only command is export".into());
    }
    let (mut base, mut head, mut out, mut key, mut at) = (None, None, None, None, None);
    let mut trusted = Vec::new();
    let mut ledger = Vec::new();
    while let Some(flag) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "--base" => base = Some(value()?),
            "--head" => head = Some(value()?),
            "--out" => out = Some(PathBuf::from(value()?)),
            "--key" => key = Some(PathBuf::from(value()?)),
            "--trusted-key" => trusted.push(PathBuf::from(value()?)),
            "--ledger-key" => ledger.push(PathBuf::from(value()?)),
            "--at" => at = Some(value()?),
            other => return Err(format!("unknown argument {other:?}")),
        }
    }
    Ok(Args {
        base: base.ok_or("--base is required")?,
        head: head.unwrap_or_else(|| "HEAD".into()),
        out: out.ok_or("--out is required")?,
        key,
        trusted,
        ledger,
        at,
    })
}

fn read_small(path: &PathBuf) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > MAX_KEY_FILE_BYTES {
        return Err(format!("{} is too large for a key file", path.display()));
    }
    std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn now() -> Result<String, String> {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "the clock is before 1970")?
        .as_millis();
    let ms = u64::try_from(ms).map_err(|_| "the clock is out of range")?;
    rfc3339_utc(ms).ok_or_else(|| "the clock is out of range".to_string())
}

/// The team server keys to pin: those named with --ledger-key, or with
/// none, the one `vibecheck login` saved on this machine, as `vibecheck
/// gate` does; never a key from the repo. Also the line that says so.
fn ledger_keys(args: &Args) -> Result<(Vec<vibecheck_core::keys::TrustedKey>, String), String> {
    let mut ledger_keys = Vec::new();
    for f in &args.ledger {
        ledger_keys.extend(parse_trusted_keys(&read_small(f)?)?);
    }
    let mut saved_note = String::new();
    if args.ledger.is_empty() {
        if let Ok(home) = std::env::var("HOME") {
            let saved = PathBuf::from(home).join(".config/vibecheck/ledger_keys");
            if saved.exists() {
                ledger_keys.extend(
                    parse_trusted_keys(&read_small(&saved)?)
                        .map_err(|e| format!("{}: {e}", saved.display()))?,
                );
                saved_note = format!(
                    "Pinned the team server key that vibecheck login saved ({}).\n",
                    saved.display()
                );
            }
        }
    }
    Ok((ledger_keys, saved_note))
}

/// How to check the pack offline. The checker counts reviews and re-runs
/// only under team server keys its reader names, never ones the pack lists
/// itself; so the line names the keys this export pinned, for the reader to
/// compare with their own.
fn offline_line(out: &std::path::Path, ledger_keys: &[vibecheck_core::keys::TrustedKey]) -> String {
    let pins: String = ledger_keys
        .iter()
        .map(|k| format!(" --ledger-key {}", encode_public_key(&k.key).trim_end()))
        .collect();
    let mut line = format!(
        "Check it offline: python3 {0}/verify.py {0}{pins}\n",
        out.display()
    );
    if !pins.is_empty() {
        line.push_str(
            "(--ledger-key is the team server key this pack was made with; compare it with \
             your team server's.)\n",
        );
    }
    line
}

fn export(args: &Args) -> Result<String, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let repo = git::Repo::open(&cwd)?;
    let base = repo.resolve(&args.base)?;
    let head = repo.resolve(&args.head)?;
    let key_path = match &args.key {
        Some(k) => k.clone(),
        None => PathBuf::from(std::env::var("HOME").map_err(|_| "HOME is not set; pass --key")?)
            .join(".config/vibecheck/signing_key"),
    };
    if args.key.is_none() && !key_path.exists() {
        return Err(format!(
            "an audit pack is signed with this machine's vibecheck key, and there is none at {}. \
             Run `vibecheck init` to make one, or pass --key <file>.",
            key_path.display()
        ));
    }
    let key = decode_signing_key(&read_small(&key_path)?)
        .map_err(|e| format!("{} is not a vibecheck signing key: {e}", key_path.display()))?;
    let mut trust = Trust::default();
    if !args.trusted.is_empty() {
        let mut listed = Vec::new();
        for f in &args.trusted {
            listed.extend(parse_trusted_keys(&read_small(f)?)?);
        }
        trust.listed = Some(listed);
    }
    let generated_at = match &args.at {
        Some(t) => t.clone(),
        None => now()?,
    };
    let (ledger_keys, saved_note) = ledger_keys(args)?;
    let collected = collect::collect(&repo, &base, &head, &trust, &ledger_keys)?;
    let input = pack::PackInput {
        repo_url: repo.remote_url(),
        base,
        head,
        generated_at,
        collected: &collected,
        trust: &trust,
        ledger_keys: &ledger_keys,
    };
    let built = pack::build(&input, &key)?;
    pack::write(&built, &args.out)?;
    let facts = pack::facts(&collected, &trust);
    let verified = collected
        .commits
        .iter()
        .filter(|c| c.status == collect::Status::Verified)
        .count();
    let mut out = saved_note;
    out.push_str(&format!(
        "Wrote the audit pack {}: {verified} of {} commits have a passed record.\n",
        args.out.display(),
        collected.commits.len()
    ));
    for f in controls::Fact::ALL {
        let mark = if facts.holds(f) { "yes" } else { "no " };
        out.push_str(&format!("  {mark} {}\n", f.plain()));
    }
    out.push_str(&offline_line(&args.out, &ledger_keys));
    Ok(out)
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let code = match parse(&argv)
        .map_err(|e| (2, e))
        .and_then(|a| export(&a).map_err(|e| (1, e)))
    {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err((code, e)) => {
            eprintln!("vibecheck-audit: {e}");
            if code == 2 {
                eprint!("{USAGE}");
            }
            code
        }
    };
    std::process::exit(code);
}
