//! `vibecheck claims` and `vibecheck gate`: wires the real git repo to the
//! gate core's pure claims report. No decision is made here.

use std::path::{Path, PathBuf};

use vibecheck_core::flow::login;
use vibecheck_core::flow::{config_dir, Exit, EXIT_FAIL, EXIT_PASS, EXIT_USAGE};
use vibecheck_core::keys::{encode_public_key, parse_trusted_keys};
use vibecheck_core::limits::MAX_KEY_FILE_BYTES;
use vibecheck_core::receipt::LEDGER_KEYS_FILE;
use vibecheck_core::traits::World;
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
    /// The lowest trust a counted record may have; `None` lets `gate` pick
    /// it from this machine's login (`settled`).
    pub require: Option<String>,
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
fn local_policy(args: &ClaimsArgs, require: &str) -> Result<policy::Policy, String> {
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
    if require != "self-signed" && keys.is_empty() {
        return Err(format!(
            "--require {require} needs at least one --ledger-key <file>; keys are never read from the repo"
        ));
    }
    let toml = format!(
        "version = 0\nserial = 0\ntrust = {require:?}\nledger_keys = [{}]\n",
        keys.join(", ")
    );
    policy::parse(toml.as_bytes())
}

/// Fills in what the reader did not name, from this machine only, never
/// the repo, and only when it is signed in to a team server: with no
/// `--ledger-key`, the shared ledger_keys file that `vibecheck login` saves
/// the team server's key to; with no `--require`, `gate` then requires
/// re-run, the strictest level a team server gives. Signed out, nothing is
/// filled in: self-signed, with only the keys named. Returns the level and,
/// for a level picked here, the line that says why.
fn settled(w: &World, args: &mut ClaimsArgs) -> Result<(String, Option<String>), String> {
    let logins = login::load(w).map_err(|e| e.message().to_string())?;
    let Some((url, saved)) = logins.iter().next() else {
        return Ok((args.require.clone().unwrap_or("self-signed".into()), None));
    };
    let shared = config_dir(w)
        .map_err(|e| e.message().to_string())?
        .join(LEDGER_KEYS_FILE);
    if args.ledger_key_files.is_empty() && shared.exists() {
        args.ledger_key_files.push(shared);
    }
    // A team server that said at login it does not re-run this repo never
    // will: then a countersignature is all it gives, and the gate says so.
    let repo = origin_repo();
    let not_rerun = saved
        .reruns
        .as_ref()
        .is_some_and(|list| repo.as_ref().is_some_and(|r| !list.contains(r)));
    match &args.require {
        Some(r) => Ok((r.clone(), None)),
        None if args.gate && !args.ledger_key_files.is_empty() && not_rerun => Ok((
            "countersigned".into(),
            Some(format!(
                "requiring countersigned, not re-run: team server {} doesn't re-run {}; \
                 --require changes it\n",
                saved.team,
                repo.unwrap_or_default()
            )),
        )),
        None if args.gate && !args.ledger_key_files.is_empty() => Ok((
            "re-run".into(),
            Some(format!(
                "requiring re-run: signed in to team {} on {url}; --require changes it\n",
                saved.team
            )),
        )),
        None => Ok(("self-signed".into(), None)),
    }
}

/// This repo as its runs name it: origin's URL without credentials, as
/// `vibecheck verify` records it. `None` with no origin.
fn origin_repo() -> Option<String> {
    let out = std::process::Command::new("git")
        .args(["config", "--get", "remote.origin.url"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let url = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Some(vibecheck_core::flow::verify::strip_credentials(&url))
}

/// The gate's text with the person's change named under its first line, and
/// the open notes of the newest review of that change, listed and never
/// counted: the gate's verdict comes only from the evidence records.
fn with_change_and_notes(w: &World, root: &Path, rev: &str, body: &str) -> String {
    let Ok(line) = vibecheck_core::flow::change_of(w, root, rev) else {
        return body.to_string();
    };
    let Some(change) = line.last() else {
        return body.to_string();
    };
    let (head, rest) = body.split_once('\n').unwrap_or((body, ""));
    let tip = line.first().map_or(rev, |c| c.id.as_str());
    let open = line.iter().find_map(|c| {
        let path = format!(".vibecheck/review/{}/report.json", c.id);
        let bytes = w
            .git
            .read_file_at(
                root,
                tip,
                &path,
                vibecheck_reviewer::limits::MAX_REVIEW_BYTES,
            )
            .ok()??;
        let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
        let open: Vec<&serde_json::Value> = v["findings"]
            .as_array()?
            .iter()
            .filter(|f| f["status"] == "open")
            .collect();
        // Counted as the review shows them: new code no claim tests is one
        // note however many files it names.
        let untested =
            |f: &&serde_json::Value| f["kind"] == "uncovered-change" && f["path"].is_string();
        let grouped = usize::from(open.iter().any(untested));
        Some(open.iter().filter(|f| !untested(f)).count() + grouped)
    });
    let notes = match open {
        Some(0) | None => String::new(),
        Some(1) => "1 review note open (not counted): see vibecheck review's report\n".to_string(),
        Some(n) => format!("{n} review notes open (not counted): see vibecheck review's report\n"),
    };
    format!(
        "{head}\nchange: {}\n{notes}{rest}",
        vibecheck_core::flow::change_name(change)
    )
}

/// The day a claim, as worded now, was first shown: the oldest record the
/// report checked for it that holds at strength shown or better and was
/// made for this exact definition. `None` when no such record is here.
fn first_shown(w: &World, root: &Path, rev: &str, claim: &serde_json::Value) -> Option<String> {
    let sha = claim["claim_sha256"].as_str()?;
    claim["evidence"]
        .as_array()?
        .iter()
        .filter(|e| e["outcome"] == "holds")
        .filter(|e| {
            matches!(
                e["strength"].as_str(),
                Some("shown" | "shown_broadly" | "proved")
            )
        })
        .filter_map(|e| {
            let path = e["path"].as_str()?;
            let bytes = w
                .git
                .read_file_at(root, rev, path, vibecheck_core::limits::MAX_RECORD_BYTES)
                .ok()??;
            let v: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            (v["claim"]["claim_sha256"] == sha).then(|| {
                v["produced_at"]
                    .as_str()
                    .and_then(|t| t.get(..10))
                    .map(String::from)
            })?
        })
        .min()
}

/// Under each claim's line, since when it has been shown as worded now.
/// Claims only the running app can show get no line: a test never shows them.
fn with_since(w: &World, root: &Path, rev: &str, json: &serde_json::Value, body: &str) -> String {
    let mut out = String::new();
    let claims: Vec<&serde_json::Value> = json["claims"]
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    for line in body.lines() {
        out.push_str(line);
        out.push('\n');
        let Some(c) = claims.iter().find(|c| {
            c["id"]
                .as_str()
                .is_some_and(|id| line.starts_with("  ") && line.contains(&format!(" {id}: ")))
        }) else {
            continue;
        };
        if c["required_strength"] == "observed" {
            continue;
        }
        out.push_str(&match first_shown(w, root, rev, c) {
            Some(day) => format!("                  first shown {day}, as worded now\n"),
            None => "                  not shown yet as worded now (no record of it failing on the old code)\n".to_string(),
        });
    }
    out
}

pub fn run(w: &World, args: &ClaimsArgs) -> Exit {
    let mut args = args.clone();
    let (require, why) = match settled(w, &mut args) {
        Ok(s) => s,
        Err(e) => return fail(EXIT_USAGE, &e),
    };
    let args = &args;
    let policy = match local_policy(args, &require) {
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
    let repo = GitRepo { root: root.clone() };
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
        let mut body = text(&report.json, args.gate);
        if !args.gate {
            body = with_since(w, &root, &args.rev, &report.json, &body);
        }
        if args.gate {
            body = with_change_and_notes(w, &root, &args.rev, &body);
        }
        format!("{}{body}", why.unwrap_or_default())
    };
    let code = if args.gate && !report.ready {
        EXIT_FAIL
    } else {
        EXIT_PASS
    };
    Exit { code, stdout }
}
