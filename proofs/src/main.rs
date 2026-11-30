//! `vibecheck-proof`: proofs (and plain tests) as vibecheck evidence.
//!
//!   vibecheck-proof run       [--claims F] [--commit REV] [--session ID] [--no-commit] [ID...]
//!   vibecheck-proof status    [--claims F] [--commit REV] [--base REV]
//!   vibecheck-proof statement ID [--claims F] [--commit REV]
//!   vibecheck-proof show      DIR
//!
//! `status` exits 0 only when every claim holds.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use vibecheck_core::keys::decode_signing_key;
use vibecheck_proof::claims::Claim;
use vibecheck_proof::git::Repo;
use vibecheck_proof::run::{self, Expect, Producer};
use vibecheck_proof::status::{self, Current, Found};

type Currents = BTreeMap<String, Current>;
type Founds = BTreeMap<String, Vec<Found>>;

const USAGE: &str = "usage:
  vibecheck-proof run       [--claims <file>] [--commit <rev>] [--session <id>] [--no-commit] [<claim id>...]
  vibecheck-proof status    [--claims <file>] [--commit <rev>] [--base <rev>]
  vibecheck-proof statement <claim id> [--claims <file>] [--commit <rev>]
  vibecheck-proof show      <record dir>
";

#[derive(Default)]
struct Args {
    command: String,
    claims: Option<String>,
    commit: Option<String>,
    base: Option<String>,
    session: Option<String>,
    no_commit: bool,
    rest: Vec<String>,
}

fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = args.iter();
    a.command = it.next().ok_or("no command")?.clone();
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--claims" => a.claims = Some(value()?),
            "--commit" => a.commit = Some(value()?),
            "--base" => a.base = Some(value()?),
            "--session" => a.session = Some(value()?),
            "--no-commit" => a.no_commit = true,
            s if s.starts_with("--") => return Err(format!("unknown flag {s}")),
            s => a.rest.push(s.to_string()),
        }
    }
    Ok(a)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match parse(&args) {
        Ok(a) => match dispatch(&a) {
            Ok(code) => code,
            Err(e) => {
                eprintln!("vibecheck-proof: {e}");
                2
            }
        },
        Err(e) => {
            eprintln!("vibecheck-proof: {e}\n{USAGE}");
            2
        }
    };
    std::process::exit(code);
}

fn dispatch(a: &Args) -> Result<i32, String> {
    if a.command == "show" {
        return show(a);
    }
    let cwd = std::env::current_dir().map_err(|e| format!("no working directory: {e}"))?;
    let repo = Repo::discover(&cwd)?;
    let claims_path = a.claims.clone().unwrap_or_else(|| "claims.toml".into());
    let commit = repo.commit_of(a.commit.as_deref().unwrap_or("HEAD"))?;
    let claims = run::load_claims(&repo, &commit, &claims_path)?
        .ok_or(format!("{claims_path} does not exist at {commit}"))?;
    match a.command.as_str() {
        "run" => run_cmd(a, &repo, &commit, &claims),
        "status" => status_cmd(a, &repo, &commit, &claims_path, &claims),
        "statement" => statement_cmd(a, &repo, &commit, &claims),
        other => Err(format!("unknown command {other}\n{USAGE}")),
    }
}

fn signing_key() -> Result<ed25519_dalek::SigningKey, String> {
    let dir = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(x) if !x.is_empty() => PathBuf::from(x).join("vibecheck"),
        _ => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?)
            .join(".config/vibecheck"),
    };
    let path = dir.join("signing_key");
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "cannot read {} ({e}); run `vibecheck init` first",
            path.display()
        )
    })?;
    decode_signing_key(&text)
}

fn run_cmd(a: &Args, repo: &Repo, commit: &str, claims: &[Claim]) -> Result<i32, String> {
    let picked: Vec<&Claim> = if a.rest.is_empty() {
        let (mine, others): (Vec<&Claim>, Vec<&Claim>) = claims
            .iter()
            .filter(|c| c.test.is_some())
            .partition(|c| matches!(c.kind(), Some("proof" | "test")));
        for c in others {
            eprintln!(
                "vibecheck-proof: skipping {} ({} evidence comes from its own tool)",
                c.id,
                c.kind().unwrap_or_default()
            );
        }
        mine
    } else {
        let mut out = Vec::new();
        for id in &a.rest {
            out.push(
                claims
                    .iter()
                    .find(|c| c.id == *id)
                    .ok_or(format!("no claim {id}"))?,
            );
        }
        out
    };
    let producer = Producer {
        repo,
        commit: commit.to_string(),
        base_commit: a.base.as_deref().and_then(|b| repo.merge_base(b, commit)),
        session: a
            .session
            .clone()
            .or_else(|| std::env::var("VIBECHECK_SESSION").ok()),
        key: signing_key()?,
    };
    let made = run::produce(&producer, &picked)?;
    let mut all_hold = true;
    for (id, dir, v) in &made {
        let label = v
            .strength
            .map_or(v.outcome.to_string(), |s| format!("{} ({s})", v.outcome));
        println!("{id:<26} {label}  {dir}");
        for w in &v.why_not {
            println!("    {w}");
        }
        all_hold &= v.outcome == "holds";
    }
    if !a.no_commit && !made.is_empty() {
        let dirs: Vec<&str> = made.iter().map(|(_, d, _)| d.as_str()).collect();
        commit_records(repo, &dirs, commit)?;
    }
    Ok(if all_hold { 0 } else { 1 })
}

fn commit_records(repo: &Repo, dirs: &[&str], commit: &str) -> Result<(), String> {
    let mut add = vec!["add", "--force", "--"];
    add.extend(dirs);
    repo.git(&add)?;
    let message = format!(
        "vibecheck-proof: evidence for {}",
        &commit[..12.min(commit.len())]
    );
    let mut c = vec![
        "commit",
        "--quiet",
        "--no-verify",
        "-m",
        &message,
        "--only",
        "--",
    ];
    c.extend(dirs);
    repo.git(&c).map(|_| ())
}

fn evaluate_at(repo: &Repo, commit: &str, claims: &[Claim]) -> Result<(Currents, Founds), String> {
    let mut current = BTreeMap::new();
    let mut found = BTreeMap::new();
    for c in claims {
        let cur = run::current(repo, commit, c)?;
        let statement = c
            .proof
            .as_ref()
            .map(|p| run::statement_at(repo, commit, p).map(|(s, _)| s.sha256));
        let e = Expect {
            claim: c,
            current: &cur,
            statement: statement.as_ref(),
        };
        found.insert(c.id.clone(), run::load_found(&repo.root, &e));
        current.insert(c.id.clone(), cur);
    }
    Ok((current, found))
}

fn status_cmd(
    a: &Args,
    repo: &Repo,
    commit: &str,
    path: &str,
    claims: &[Claim],
) -> Result<i32, String> {
    let (current, found) = evaluate_at(repo, commit, claims)?;
    let base_claims = match &a.base {
        Some(b) => {
            let mb = repo
                .merge_base(b, commit)
                .ok_or(format!("{b} and {commit} share no history"))?;
            run::load_claims(repo, &mb, path)?
        }
        None => None,
    };
    let views = status::evaluate(claims, &current, &found, base_claims.as_deref());
    print!("{}", status::render(&views, commit));
    Ok(if views.iter().all(|v| v.holds() || v.state == "retired") {
        0
    } else {
        1
    })
}

fn statement_cmd(a: &Args, repo: &Repo, commit: &str, claims: &[Claim]) -> Result<i32, String> {
    let id = a.rest.first().ok_or("which claim?")?;
    let c = claims
        .iter()
        .find(|c| c.id == *id)
        .ok_or(format!("no claim {id}"))?;
    let p = c
        .proof
        .as_ref()
        .ok_or(format!("{id} is not a proof claim"))?;
    let (st, unchecked) = run::statement_at(repo, commit, p)?;
    print!("{}", st.text);
    for u in &unchecked {
        println!("// not checked by Verus: {u}");
    }
    for o in &st.caller_obligations {
        println!("// assumed: {o}");
    }
    println!("// statement_sha256 = \"{}\"", st.sha256);
    Ok(0)
}

fn show(a: &Args) -> Result<i32, String> {
    let dir = Path::new(a.rest.first().ok_or("which record directory?")?);
    let bytes =
        std::fs::read(dir.join("record.json")).map_err(|e| format!("cannot read record: {e}"))?;
    let log_of = |p: &str| {
        let safe = !p.starts_with('/') && p.split('/').all(|s| !s.is_empty() && s != "..");
        safe.then(|| std::fs::read(dir.join(p)).ok()).flatten()
    };
    match vibecheck_proof::record::check(&bytes, &log_of) {
        Ok((r, v)) => {
            print!("{}", status::render_record(&r, &v));
            Ok(0)
        }
        Err(e) => {
            println!("Can't tell: this record does not check out ({e}). It does not count.");
            Ok(1)
        }
    }
}
