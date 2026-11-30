//! `vibecheck claims` and `vibecheck gate`: wires the real git repo to the
//! gate core's pure claims report. No decision is made here.

use std::path::PathBuf;

use vibecheck_core::flow::{Exit, EXIT_FAIL, EXIT_PASS, EXIT_USAGE};
use vibecheck_core::keys::{encode_public_key, parse_trusted_keys};
use vibecheck_core::limits::MAX_KEY_FILE_BYTES;
use vibecheck_gate::os::GitRepo;
use vibecheck_gate_core::load::Cache;
use vibecheck_gate_core::policy;
use vibecheck_gate_core::report::{claims_report, text};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimsArgs {
    /// `gate` exits 1 unless ready; `claims` only reports.
    pub gate: bool,
    pub rev: String,
    pub base: Option<String>,
    /// The lowest trust a counted record may have.
    pub require: String,
    pub ledger_key_files: Vec<PathBuf>,
    pub json: bool,
    /// The claims file, as a path from the repo root.
    pub claims_file: String,
}

fn fail(code: i32, m: &str) -> Exit {
    eprintln!("vibecheck: {m}");
    Exit {
        code,
        stdout: String::new(),
    }
}

/// The policy a local reader applies: the claim's own required strength,
/// at the trust asked for, with ledger keys only from files the reader names.
/// Each file is read as the shared ledger_keys file is: one key per line,
/// blank lines and `#` lines skipped, anything else an error naming it.
fn local_policy(args: &ClaimsArgs) -> Result<policy::Policy, String> {
    let mut keys = Vec::new();
    for f in &args.ledger_key_files {
        let name = f.display();
        let size = std::fs::metadata(f)
            .map_err(|e| format!("{name}: {e}"))?
            .len();
        if size > MAX_KEY_FILE_BYTES {
            return Err(format!("{name}: larger than {MAX_KEY_FILE_BYTES} bytes"));
        }
        let text = std::fs::read_to_string(f).map_err(|e| format!("{name}: {e}"))?;
        let parsed = parse_trusted_keys(&text).map_err(|e| {
            format!("{name}: {e} (a ledger key file holds one base64 public key per line; blank lines and lines starting with # are skipped)")
        })?;
        if parsed.is_empty() {
            return Err(format!("{name}: holds no ledger key"));
        }
        // Canonical base64 only, so nothing from the file reaches the policy text.
        keys.extend(
            parsed
                .iter()
                .map(|k| format!("{:?}", encode_public_key(&k.key).trim_end())),
        );
    }
    if args.require != "self-signed" && keys.is_empty() {
        return Err(format!(
            "--require {} needs at least one --ledger-key <file>; keys are never read from the repo",
            args.require
        ));
    }
    let toml = format!(
        "version = 0\nserial = 0\ntrust = {:?}\nledger_keys = [{}]\n",
        args.require,
        keys.join(", ")
    );
    policy::parse(toml.as_bytes())
}

pub fn run(args: &ClaimsArgs) -> Exit {
    let policy = match local_policy(args) {
        Ok(p) => p,
        Err(e) => return fail(EXIT_USAGE, &e),
    };
    let root = match std::process::Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .output()
    {
        Ok(o) if o.status.success() => PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()),
        _ => return fail(EXIT_USAGE, "not inside a git repository"),
    };
    let repo = GitRepo { root };
    let cache = Cache::default();
    let report = match claims_report(
        &repo,
        &args.rev,
        args.base.as_deref(),
        &args.claims_file,
        &policy,
        &cache,
    ) {
        Ok(r) => r,
        Err(e) => return fail(vibecheck_core::flow::EXIT_INTERNAL, &e),
    };
    let stdout = if args.json {
        format!("{}\n", report.json)
    } else {
        text(&report.json)
    };
    let code = if args.gate && !report.ready {
        EXIT_FAIL
    } else {
        EXIT_PASS
    };
    Exit { code, stdout }
}
