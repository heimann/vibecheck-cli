//! `vibecheck-gate`: parses arguments, builds the real git repo and state
//! directory, runs one flow from the gate core, and exits with its code.

use vibecheck_gate::os;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use vibecheck_core::keys::{
    decode_signing_key, encode_public_key, encode_signing_key, sign, signing_key_from_seed,
};
use vibecheck_gate_core::evidence::RawRecord;
use vibecheck_gate_core::gate::{Gate, Report};
use vibecheck_gate_core::limits::{MAX_LOG_BYTES, MAX_RECORD_BYTES};
use vibecheck_gate_core::load::{log_paths, Cache};
use vibecheck_gate_core::policy::{approval_message, policy_message, APPROVAL_SCHEMA};
use vibecheck_gate_core::state::{self, OWNER_KEY};
use vibecheck_gate_core::traits::Store as _;

const USAGE: &str = "usage: vibecheck-gate [--state <dir>] [--repo <dir>] <command>

The person who owns the gate:
  keygen <dir>                         make an owner key pair (keep the private key away from agents)
  init <owner.pub>                     set the gate's owner key, once
  sign-policy <policy.toml> --key <k>  print the owner's signature for a policy
  policy <policy.toml> <policy.sig>    install a signed policy with a higher serial
  sign-approval --key <k> <item>...    print an approval: 'file <path> <blob>', 'claim <id> <sha>', 'retire <id>', 'retire-record <id> <sha>'
  approve <approval.json>              store an approval

Write time (changes nothing):
  check [<rev>] [--json]               exit 0 only if <rev> (default HEAD) may go live now

Deploy time:
  ship <rev> --deploy <command>        run <command> and make <rev> live, only if the gate allows it

Runtime:
  submit <record.json> [--logs <dir>]  hand the gate evidence from outside the repo
  observe <record.json> [--logs <dir>] --rollback <command>
                                       submit production's evidence, then roll back or flag
  recheck --rollback <command>         re-ask about what is live, with everything known now
  status                               what is live, earlier versions, and flags

Deploy and rollback commands get the commit in $VIBECHECK_GATE_COMMIT.
Exit: 0 yes, 1 no, 2 usage, 4 error.
";

const EXIT_YES: i32 = 0;
const EXIT_NO: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_ERROR: i32 = 4;
const MAX_ARGS: usize = 1100;

struct Ctx {
    state: PathBuf,
    repo: PathBuf,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&args) {
        Ok(code) => code,
        Err(Fail::Usage(m)) => {
            eprintln!("vibecheck-gate: {m}\n{USAGE}");
            EXIT_USAGE
        }
        Err(Fail::Error(m)) => {
            eprintln!("vibecheck-gate: {m}");
            EXIT_ERROR
        }
    };
    std::process::exit(code);
}

enum Fail {
    Usage(String),
    Error(String),
}

impl From<String> for Fail {
    fn from(s: String) -> Fail {
        Fail::Error(s)
    }
}

fn usage<T>(m: &str) -> Result<T, Fail> {
    Err(Fail::Usage(m.to_string()))
}

fn default_state() -> PathBuf {
    if let Some(s) = std::env::var_os("VIBECHECK_GATE_STATE") {
        return PathBuf::from(s);
    }
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join(".local/state/vibecheck-gate")
}

/// Splits `--name value` options from positional arguments.
fn split(
    args: &[String],
    flags: &[&str],
    switches: &[&str],
) -> Result<(Vec<String>, BTreeMap<String, String>), Fail> {
    let mut pos = Vec::new();
    let mut opts = BTreeMap::new();
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if switches.contains(&a.as_str()) {
            opts.insert(a.clone(), String::new());
            i += 1;
        } else if flags.contains(&a.as_str()) {
            let v = args
                .get(i + 1)
                .ok_or_else(|| Fail::Usage(format!("{a} needs a value")))?;
            if opts.insert(a.clone(), v.clone()).is_some() {
                return usage(&format!("{a} given twice"));
            }
            i += 2;
        } else if a.starts_with("--") {
            return usage(&format!("unknown option {a}"));
        } else {
            pos.push(a.clone());
            i += 1;
        }
    }
    Ok((pos, opts))
}

fn run(args: &[String]) -> Result<i32, Fail> {
    if args.len() > MAX_ARGS {
        return usage("too many arguments");
    }
    let mut ctx = Ctx {
        state: default_state(),
        repo: std::env::current_dir().map_err(|e| e.to_string())?,
    };
    let mut rest = args;
    while let Some(first) = rest.first() {
        match first.as_str() {
            "--state" | "--repo" => {
                let v = rest
                    .get(1)
                    .ok_or_else(|| Fail::Usage(format!("{first} needs a value")))?;
                if first == "--state" {
                    ctx.state = PathBuf::from(v);
                } else {
                    ctx.repo = PathBuf::from(v);
                }
                rest = &rest[2..];
            }
            _ => break,
        }
    }
    let Some((command, rest)) = rest.split_first() else {
        return usage("no command");
    };
    match command.as_str() {
        "keygen" => keygen(rest),
        "init" => init(&ctx, rest),
        "sign-policy" => sign_policy(rest),
        "sign-approval" => sign_approval(rest),
        "policy" => with_gate(&ctx, true, |g, now| {
            let [file, sig] = rest else {
                return usage("policy <policy.toml> <policy.sig>");
            };
            let serial = g.set_policy(
                &read(file, 256 * 1024)?,
                &String::from_utf8_lossy(&read(sig, 4096)?),
                now,
            )?;
            println!("policy serial {serial} is in force");
            Ok(EXIT_YES)
        }),
        "approve" => with_gate(&ctx, true, |g, now| {
            let [file] = rest else {
                return usage("approve <approval.json>");
            };
            for item in g.approve(&read(file, 256 * 1024)?, now)? {
                println!("approved: {item}");
            }
            Ok(EXIT_YES)
        }),
        "check" => check(&ctx, rest),
        "ship" => ship(&ctx, rest),
        "submit" => with_gate(&ctx, true, |g, _| {
            let (pos, opts) = split(rest, &["--logs"], &[])?;
            let [file] = pos.as_slice() else {
                return usage("submit <record.json> [--logs <dir>]");
            };
            let sha = g.submit(raw_record(file, opts.get("--logs"))?)?;
            println!("accepted evidence {sha}");
            Ok(EXIT_YES)
        }),
        "observe" => observe(&ctx, rest),
        "recheck" => recheck(&ctx, rest),
        "status" => status(&ctx),
        other => usage(&format!("unknown command {other}")),
    }
}

fn read(path: &str, max: u64) -> Result<Vec<u8>, Fail> {
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read {path}: {e}"))?;
    if meta.len() > max {
        return Err(Fail::Error(format!("{path} is larger than {max} bytes")));
    }
    std::fs::read(path).map_err(|e| Fail::Error(format!("cannot read {path}: {e}")))
}

fn now() -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0));
    vibecheck_core::time::rfc3339_utc(ms).unwrap_or_default()
}

/// Runs `f` with a gate over the real repo and state; `write` holds the lock.
fn with_gate(
    ctx: &Ctx,
    write: bool,
    f: impl FnOnce(&Gate, &str) -> Result<i32, Fail>,
) -> Result<i32, Fail> {
    let store = os::DirStore {
        root: ctx.state.clone(),
    };
    let lock = if write { Some(store.lock()?) } else { None };
    let repo = os::GitRepo {
        root: ctx.repo.clone(),
    };
    let cache = Cache::default();
    let gate = Gate {
        repo: &repo,
        store: &store,
        cache: &cache,
    };
    let result = f(&gate, &now());
    drop(lock);
    result
}

fn keygen(rest: &[String]) -> Result<i32, Fail> {
    let [dir] = rest else {
        return usage("keygen <dir>");
    };
    let dir = Path::new(dir);
    let mut bytes = [0u8; 32];
    let mut f = std::fs::File::open("/dev/urandom").map_err(|e| e.to_string())?;
    std::io::Read::read_exact(&mut f, &mut bytes).map_err(|e| e.to_string())?;
    let key = signing_key_from_seed(bytes);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let private = dir.join("owner.key");
    if private.exists() {
        return Err(Fail::Error(format!("{} already exists", private.display())));
    }
    write_private(&private, encode_signing_key(&key).as_bytes())?;
    std::fs::write(
        dir.join("owner.pub"),
        encode_public_key(&key.verifying_key()),
    )
    .map_err(|e| e.to_string())?;
    println!(
        "wrote {} and owner.pub; give the gate owner.pub only",
        private.display()
    );
    Ok(EXIT_YES)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), Fail> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt as _;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(|e| Fail::Error(e.to_string()))
}

fn init(ctx: &Ctx, rest: &[String]) -> Result<i32, Fail> {
    let [file] = rest else {
        return usage("init <owner.pub>");
    };
    let text =
        String::from_utf8(read(file, 4096)?).map_err(|_| "owner key is not UTF-8".to_string())?;
    let key = vibecheck_core::keys::decode_public_key(text.trim())?;
    let store = os::DirStore {
        root: ctx.state.clone(),
    };
    let _lock = store.lock()?;
    if let Some(existing) = store.read(OWNER_KEY, 4096)? {
        if String::from_utf8_lossy(&existing).trim() == text.trim() {
            println!("the gate already has this owner key");
            return Ok(EXIT_YES);
        }
        return Err(Fail::Error(
            "the gate already has a different owner key; it is set once".into(),
        ));
    }
    store.write_atomic(OWNER_KEY, format!("{}\n", text.trim()).as_bytes())?;
    println!("gate owner is key {}", key.key_id);
    Ok(EXIT_YES)
}

fn owner_key(opts: &BTreeMap<String, String>) -> Result<ed25519_dalek::SigningKey, Fail> {
    let path = opts
        .get("--key")
        .ok_or_else(|| Fail::Usage("--key <owner.key> is required".into()))?;
    let text = String::from_utf8(read(path, 4096)?).map_err(|_| "key is not UTF-8".to_string())?;
    Ok(decode_signing_key(&text)?)
}

fn sign_policy(rest: &[String]) -> Result<i32, Fail> {
    let (pos, opts) = split(rest, &["--key"], &[])?;
    let [file] = pos.as_slice() else {
        return usage("sign-policy <policy.toml> --key <owner.key>");
    };
    let key = owner_key(&opts)?;
    let bytes = read(file, 256 * 1024)?;
    vibecheck_gate_core::policy::parse(&bytes)?;
    println!("{}", sign(&key, &policy_message(&bytes)));
    Ok(EXIT_YES)
}

fn sign_approval(rest: &[String]) -> Result<i32, Fail> {
    let (items, opts) = split(rest, &["--key", "--note"], &[])?;
    if items.is_empty() {
        return usage("sign-approval --key <owner.key> [--note <text>] <item>...");
    }
    let key = owner_key(&opts)?;
    let mut v = serde_json::json!({
        "schema": APPROVAL_SCHEMA,
        "items": items,
        "note": opts.get("--note").cloned().unwrap_or_default(),
        "signature": {"alg": "ed25519", "key_id": vibecheck_core::keys::key_id(&key.verifying_key()), "sig": ""},
    });
    v["signature"]["sig"] = serde_json::json!(sign(&key, &approval_message(&v)?));
    println!("{v}");
    Ok(EXIT_YES)
}

fn raw_record(file: &str, logs: Option<&String>) -> Result<RawRecord, Fail> {
    let bytes = read(file, MAX_RECORD_BYTES)?;
    let dir = match logs {
        Some(d) => PathBuf::from(d),
        None => Path::new(file)
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf),
    };
    let mut map = BTreeMap::new();
    for path in log_paths(&bytes)? {
        let full = dir.join(&path);
        map.insert(path, read(&full.to_string_lossy(), MAX_LOG_BYTES)?);
    }
    let receipt_path = dir.join(vibecheck_core::receipt::RECEIPT_FILE);
    let receipt = if receipt_path.exists() {
        Some(read(&receipt_path.to_string_lossy(), MAX_RECORD_BYTES)?)
    } else {
        None
    };
    Ok(RawRecord {
        origin: file.to_string(),
        bytes,
        logs: map,
        receipt,
    })
}

fn check(ctx: &Ctx, rest: &[String]) -> Result<i32, Fail> {
    let (pos, opts) = split(rest, &[], &["--json"])?;
    let rev = match pos.as_slice() {
        [] => "HEAD".to_string(),
        [r] => r.clone(),
        _ => return usage("check [<rev>] [--json]"),
    };
    with_gate(ctx, false, |g, _| {
        let r = g.check(&rev)?;
        if opts.contains_key("--json") {
            println!(
                "{}",
                serde_json::to_string_pretty(&r).map_err(|e| e.to_string())?
            );
        } else {
            print!("{}", render(&r, "may go live"));
        }
        Ok(if r.may_ship { EXIT_YES } else { EXIT_NO })
    })
}

fn ship(ctx: &Ctx, rest: &[String]) -> Result<i32, Fail> {
    let (pos, opts) = split(rest, &["--deploy"], &[])?;
    let ([rev], Some(deploy)) = (pos.as_slice(), opts.get("--deploy")) else {
        return usage("ship <rev> --deploy <command>");
    };
    let repo = ctx.repo.clone();
    with_gate(ctx, true, |g, now| {
        let r = g.ship(rev, now, &mut |c| os::run_step(deploy, &repo, c))?;
        print!("{}", render(&r, "shipped"));
        Ok(if r.may_ship { EXIT_YES } else { EXIT_NO })
    })
}

fn observe(ctx: &Ctx, rest: &[String]) -> Result<i32, Fail> {
    let (pos, opts) = split(rest, &["--logs", "--rollback"], &[])?;
    let ([file], Some(rollback)) = (pos.as_slice(), opts.get("--rollback")) else {
        return usage("observe <record.json> [--logs <dir>] --rollback <command>");
    };
    let raw = raw_record(file, opts.get("--logs"))?;
    let repo = ctx.repo.clone();
    with_gate(ctx, true, |g, now| {
        let (sha, flag) = g.observe(raw, now, &mut |c| os::run_step(rollback, &repo, c))?;
        println!("accepted evidence {sha}");
        Ok(print_flag(flag))
    })
}

fn recheck(ctx: &Ctx, rest: &[String]) -> Result<i32, Fail> {
    let (pos, opts) = split(rest, &["--rollback"], &[])?;
    let (true, Some(rollback)) = (pos.is_empty(), opts.get("--rollback")) else {
        return usage("recheck --rollback <command>");
    };
    let repo = ctx.repo.clone();
    with_gate(ctx, true, |g, now| {
        let flag = g.recheck(now, &mut |c| os::run_step(rollback, &repo, c))?;
        Ok(print_flag(flag))
    })
}

fn print_flag(flag: Option<state::Flag>) -> i32 {
    match flag {
        None => {
            println!("what is live still holds as far as anything says");
            EXIT_YES
        }
        Some(f) => {
            println!(
                "production contradicts {} at {}: {}",
                f.claims.join(", "),
                f.commit,
                f.action
            );
            EXIT_NO
        }
    }
}

fn status(ctx: &Ctx) -> Result<i32, Fail> {
    let store = os::DirStore {
        root: ctx.state.clone(),
    };
    let st = state::load(&store)?;
    match &st.live {
        Some(l) => println!("live: {} since {}", l.commit, l.since),
        None => println!("live: nothing yet"),
    }
    for h in st.history.iter().rev() {
        println!("before: {} since {}", h.commit, h.since);
    }
    for f in &st.flags {
        println!(
            "flag {}: {} broke {}: {}",
            f.at,
            f.commit,
            f.claims.join(", "),
            f.action
        );
    }
    println!("policy serial in force: {}", st.seen_serial);
    Ok(EXIT_YES)
}

/// The report in plain words: every claim with its state, strength labels
/// with their trust, what is missing, and what is not proven.
fn render(r: &Report, yes: &str) -> String {
    let mut out = String::new();
    let verdict = if r.may_ship {
        yes.to_uppercase()
    } else {
        "REFUSED".to_string()
    };
    out.push_str(&format!("{verdict}: {} (tree {})\n", r.commit, r.tree));
    if let Some(live) = &r.live {
        out.push_str(&format!("live now: {live}\n"));
    }
    for p in &r.problems {
        out.push_str(&format!("  problem: {p}\n"));
    }
    if !r.touched.is_empty() {
        out.push_str(&format!("this change touches: {}\n", r.touched.join(", ")));
    }
    for c in &r.claims {
        out.push_str(&format!("claim {} [{}]: {}\n", c.id, c.state, c.says));
        out.push_str(&format!(
            "  needs: {} at least {}\n",
            c.required.join(" and "),
            c.trust_needed
        ));
        for e in &c.counted {
            out.push_str(&format!(
                "  evidence: {} {} {} ({}) {}\n",
                e.kind,
                e.outcome,
                e.strength.as_deref().unwrap_or("-"),
                e.trust,
                e.origin
            ));
        }
        for m in &c.missing {
            out.push_str(&format!("  missing: {m}\n"));
        }
        for n in &c.not_proven {
            out.push_str(&format!("  not proven: {n}\n"));
        }
    }
    for id in &r.retired {
        out.push_str(&format!(
            "retired: claim {id} is live and gone from this change\n"
        ));
    }
    for c in &r.cant_tell {
        out.push_str(&format!("can't tell: {} ({})\n", c.origin, c.why));
    }
    for c in &r.out_of_date {
        out.push_str(&format!(
            "out of date: {} cannot be checked ({}) and says it was made for other code\n",
            c.origin, c.why
        ));
    }
    for line in &r.retired_records {
        out.push_str(&format!("flag: {line}\n"));
    }
    out
}
