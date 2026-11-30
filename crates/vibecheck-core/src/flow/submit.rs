//! `vibecheck submit`: send a bundle and its logs to a ledger, check the
//! receipt it returns, and save it as `receipt.json` beside the bundle.
//!
//! Requests go through `curl` (`flow/http.rs`). The write token comes from
//! `$VIBECHECK_LEDGER_TOKEN`, else from `vibecheck login` for that ledger,
//! and reaches curl in a private header file, never on a command line.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::bundle::{canonical_bytes, Attestation, Verdict, BUNDLE_FILE};
use crate::digest::sha256_hex;
use crate::evidence::{check, RECORD_FILE};
use crate::flow::evidence_add::read_raw;
use crate::flow::http::{self, base_url};
use crate::flow::login;
use crate::flow::records::EVIDENCE_DIR;
use crate::flow::{
    absolute, config_dir, internal, random_suffix, read_text, stopped, Exit, Stop, EXIT_FAIL,
    EXIT_PASS,
};
use crate::keys::{parse_trusted_keys, Trust, TrustedKey};
use crate::limits::{
    LEDGER_TIMEOUT_SECS, MAX_BUNDLES_READ, MAX_BUNDLE_BYTES, MAX_KEY_FILE_BYTES, MAX_RECEIPT_BYTES,
};
use crate::receipt::{self, Receipt, LEDGER_KEYS_FILE, RECEIPT_FILE};
use crate::traits::World;
use crate::validate::check_authentic;

pub const TOKEN_VAR: &str = "VIBECHECK_LEDGER_TOKEN";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitArgs {
    /// `attestation.json` or the directory holding it.
    pub bundle: PathBuf,
    /// Base URL of the ledger, such as `http://localhost:4100`.
    pub ledger: String,
    pub ledger_key_files: Vec<PathBuf>,
    /// Wait this long for the ledger to re-run the bundle itself; then exit
    /// 0 only if its re-run agreed.
    pub wait_secs: Option<u64>,
}

pub fn run(w: &World, args: &SubmitArgs) -> Exit {
    match submit(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

/// Pinned ledger keys: `ledger_keys` in the config dir, then `extra` files.
/// Strict only: a receipt counts only when its key is one of these.
pub fn load_ledger_keys(w: &World, extra: &[PathBuf]) -> Result<Vec<TrustedKey>, Stop> {
    let mut files = Vec::new();
    let shared = config_dir(w)?.join(LEDGER_KEYS_FILE);
    if w.fs.exists(&shared).map_err(internal)? {
        files.push(shared);
    }
    files.extend(extra.iter().cloned());
    let mut keys = Vec::new();
    for file in files {
        let text = read_text(w, &file, MAX_KEY_FILE_BYTES)?;
        keys.extend(
            parse_trusted_keys(&text)
                .map_err(|e| Stop::Usage(format!("{}: {e}", file.display())))?,
        );
    }
    Ok(keys)
}

struct Plan {
    url: String,
    wait_secs: Option<u64>,
    dir: PathBuf,
    work: PathBuf,
    header: PathBuf,
}

fn submit(w: &World, args: &SubmitArgs) -> Result<Exit, Stop> {
    let url = base_url(&args.ledger, "--ledger")?;
    let token = login::token_for(w, &url)?;
    let pinned = load_ledger_keys(w, &args.ledger_key_files)?;
    let cwd = w.fs.current_dir().map_err(internal)?;
    let file = bundle_file(&absolute(&cwd, &args.bundle)?);
    let dir = file
        .parent()
        .ok_or_else(|| Stop::Usage("bad bundle path".into()))?
        .to_path_buf();
    let bytes =
        w.fs.read(&file, MAX_BUNDLE_BYTES)
            .map_err(|e| Stop::Usage(format!("cannot read {}: {e}", file.display())))?;
    // Only send what `validate` would call authentic; the ledger checks again.
    let bundle = check_authentic(&bytes, &Trust::default())
        .map_err(|e| Stop::Usage(format!("not sending an invalid bundle: {e}")))?;
    let work = dir.join(format!(".submit-{}", random_suffix(w)?));
    w.fs.create_dir_all(&work).map_err(internal)?;
    let plan = Plan {
        url,
        wait_secs: args.wait_secs,
        header: work.join("header"),
        dir,
        work,
    };
    let result =
        w.fs.write_atomic(
            &plan.header,
            format!("Authorization: Bearer {token}\n").as_bytes(),
            true,
        )
        .map_err(internal)
        .and_then(|()| send(w, &plan, &bundle, &file, &bytes, &pinned));
    if let Err(e) = w.fs.remove_dir_all(&plan.work) {
        w.proc.stderr_line(&format!(
            "vibecheck: warning: cannot remove {}: {e}",
            plan.work.display()
        ));
    }
    result
}

fn bundle_file(path: &Path) -> PathBuf {
    if path.file_name().and_then(|n| n.to_str()) == Some(BUNDLE_FILE) {
        path.to_path_buf()
    } else {
        path.join(BUNDLE_FILE)
    }
}

fn send(
    w: &World,
    plan: &Plan,
    bundle: &Attestation,
    file: &Path,
    bytes: &[u8],
    pinned: &[TrustedKey],
) -> Result<Exit, Stop> {
    let steps = bundle.all_steps();
    for (i, step) in steps.iter().enumerate() {
        let path = plan.dir.join(&step.log_path);
        let target = format!("{}/v1/logs/{}", plan.url, step.log_sha256);
        let (status, body) = request(
            w,
            plan,
            &format!("log{i}"),
            "PUT",
            Some(&path),
            &target,
            LEDGER_TIMEOUT_SECS,
        )?;
        if status != 200 && status != 201 {
            return Ok(rejected(&format!("log {}", step.log_path), status, &body));
        }
    }
    let target = format!("{}/v1/records", plan.url);
    let (status, body) = request(
        w,
        plan,
        "record",
        "POST",
        Some(file),
        &target,
        LEDGER_TIMEOUT_SECS,
    )?;
    if status != 200 && status != 201 {
        return Ok(rejected("the bundle", status, &body));
    }
    let receipt_bytes = canonical_file(&body)?;
    let checked = check_receipt(&receipt_bytes, bytes, pinned);
    let r = match checked {
        Ok(r) => r,
        Err(e) => {
            return Ok(fail(format!(
                "INVALID: the ledger's receipt does not check out: {e}\n"
            )))
        }
    };
    let out = plan.dir.join(RECEIPT_FILE);
    w.fs.write_atomic(&out, &receipt_bytes, false)
        .map_err(internal)?;
    let mut exit = accepted(&plan.url, steps.len(), &r, &out);
    exit.stdout
        .push_str(&commit_run_receipt(w, plan, bundle, "ledger receipt"));
    let (said, sent) = send_records(w, plan, bundle, pinned);
    exit.stdout.push_str(&said);
    match plan.wait_secs {
        Some(secs) => {
            let mut exit = wait_rerun(w, plan, bundle, bytes, pinned, secs, exit)?;
            if exit.code == EXIT_PASS {
                exit.stdout
                    .push_str(&rerun_records(w, plan, bundle, &sent, pinned));
            }
            Ok(exit)
        }
        None => Ok(exit),
    }
}

/// Commits the run's `receipt.json` beside its bundle, as record receipts
/// are committed, so a clone carries it too. A bundle outside the repo, or a
/// commit that fails, is reported; it never changes the exit code.
fn commit_run_receipt(w: &World, plan: &Plan, bundle: &Attestation, what: &str) -> String {
    let file = plan.dir.join(RECEIPT_FILE);
    let repo = match w.fs.current_dir().and_then(|cwd| w.git.repo_root(&cwd)) {
        Ok(repo) => repo,
        Err(e) => return format!("warning: {what} saved but not committed: {e}\n"),
    };
    if !file.starts_with(repo.join(".vibecheck")) {
        return format!(
            "warning: {what} saved but not committed: {} is not under this repo's .vibecheck/\n",
            file.display()
        );
    }
    let head = bundle.subject.head_commit.get(..12).unwrap_or_default();
    let message = format!("vibecheck: {what} for {head}");
    match w
        .git
        .commit_proof(&repo, std::slice::from_ref(&file), &message)
    {
        Ok(c) => format!("ok: {what} committed as {}\n", c.get(..12).unwrap_or(&c)),
        Err(e) => format!("warning: {what} saved but not committed: {e}\n"),
    }
}

/// Sends the evidence records this run committed, so each gets its own
/// receipt, saves each receipt beside its record, and commits them. A record
/// that does not go through is reported and stays self-signed; it never
/// changes the exit code, which is about the bundle. Also returns the
/// directories of the records that went through.
fn send_records(
    w: &World,
    plan: &Plan,
    bundle: &Attestation,
    pinned: &[TrustedKey],
) -> (String, Vec<PathBuf>) {
    let found =
        w.fs.current_dir()
            .and_then(|cwd| w.git.repo_root(&cwd))
            .and_then(|repo| run_records(w, &repo, bundle).map(|dirs| (repo, dirs)));
    let (repo, dirs) = match found {
        Ok(found) => found,
        Err(e) => {
            return (
                format!("warning: evidence records not sent: {e}\n"),
                Vec::new(),
            )
        }
    };
    let mut out = String::new();
    let mut saved = Vec::new();
    for (i, dir) in dirs.iter().enumerate() {
        let name = dir.strip_prefix(&repo).unwrap_or(dir).display().to_string();
        match send_record(w, plan, dir, i, pinned) {
            Ok(line) => {
                out.push_str(&format!("ok: record {name}: {line}\n"));
                saved.push(dir.clone());
            }
            Err(e) => out.push_str(&format!(
                "warning: record {name} not countersigned, it stays self-signed: {e}\n"
            )),
        }
    }
    if !saved.is_empty() {
        let head = bundle.subject.head_commit.get(..12).unwrap_or_default();
        let message = format!("vibecheck: ledger receipts for {head}");
        match w.git.commit_proof(&repo, &saved, &message) {
            Ok(c) => out.push_str(&format!(
                "ok: {} record receipts committed as {}\n",
                saved.len(),
                c.get(..12).unwrap_or(&c)
            )),
            Err(e) => out.push_str(&format!(
                "warning: record receipts saved but not committed: {e}\n"
            )),
        }
    }
    (out, saved)
}

/// After the ledger's re-run of the bundle agreed: asks for each sent
/// record's own re-run receipt and, when it checks out under a pinned key and
/// says re_ran, saves it as the record's receipt.json and commits it. The
/// gate counts a record as re-run only by its own receipt. A record the
/// ledger did not re-run keeps the receipt it has; nothing here changes the
/// exit code.
fn rerun_records(
    w: &World,
    plan: &Plan,
    bundle: &Attestation,
    dirs: &[PathBuf],
    pinned: &[TrustedKey],
) -> String {
    let repo = match w.fs.current_dir().and_then(|cwd| w.git.repo_root(&cwd)) {
        Ok(repo) => repo,
        Err(e) => return format!("warning: record re-run receipts not fetched: {e}\n"),
    };
    let mut out = String::new();
    let mut saved = Vec::new();
    for (i, dir) in dirs.iter().enumerate() {
        let name = dir.strip_prefix(&repo).unwrap_or(dir).display().to_string();
        match rerun_record(w, plan, dir, i, pinned) {
            Ok(()) => {
                out.push_str(&format!(
                    "ok: record {name}: re-run by the ledger, which got the same result\n"
                ));
                saved.push(dir.clone());
            }
            Err(e) => out.push_str(&format!(
                "note: record {name} is not re-run, it keeps its receipt: {e}\n"
            )),
        }
    }
    if !saved.is_empty() {
        let head = bundle.subject.head_commit.get(..12).unwrap_or_default();
        let message = format!("vibecheck: ledger re-run receipts for {head}");
        match w.git.commit_proof(&repo, &saved, &message) {
            Ok(c) => out.push_str(&format!(
                "ok: {} record re-run receipts committed as {}\n",
                saved.len(),
                c.get(..12).unwrap_or(&c)
            )),
            Err(e) => out.push_str(&format!(
                "warning: record re-run receipts saved but not committed: {e}\n"
            )),
        }
    }
    out
}

fn rerun_record(
    w: &World,
    plan: &Plan,
    dir: &Path,
    n: usize,
    pinned: &[TrustedKey],
) -> Result<(), String> {
    let raw = read_raw(w, &dir.join(RECORD_FILE), dir)?;
    let target = format!(
        "{}/v1/records/{}/rerun?wait=0",
        plan.url,
        sha256_hex(&raw.bytes)
    );
    let (status, body) = request(
        w,
        plan,
        &format!("rr{n}"),
        "GET",
        None,
        &target,
        LEDGER_TIMEOUT_SECS,
    )
    .map_err(|e| e.message().to_string())?;
    if status != 200 {
        return Err(format!("the ledger has no re-run of it (HTTP {status})"));
    }
    let receipt_bytes = canonical_file(&body).map_err(|e| e.message().to_string())?;
    let r = receipt::check(&receipt_bytes, &raw.bytes, pinned)
        .map_err(|e| format!("its re-run receipt does not check out: {e}"))?;
    if !r.re_ran() {
        return Err("its re-run receipt does not say re_ran".into());
    }
    w.fs.write_atomic(&dir.join(RECEIPT_FILE), &receipt_bytes, false)
        .map_err(|e| e.to_string())
}

/// The committed records about the bundle's exact commit and tree, for the
/// claims it ran, that have no receipt yet. A record that fails the shared
/// checker is left out; the ledger would refuse it anyway.
fn run_records(w: &World, repo: &Path, bundle: &Attestation) -> Result<Vec<PathBuf>, String> {
    let Some(claims) = &bundle.claims else {
        return Ok(Vec::new());
    };
    let ids = claims
        .new
        .iter()
        .map(|n| &n.id)
        .chain(claims.kept.iter().map(|k| &k.id));
    let mut dirs = Vec::new();
    for id in ids {
        let parent = repo.join(EVIDENCE_DIR).join(id);
        if !w.fs.exists(&parent)? {
            continue;
        }
        for name in w.fs.list_dir(&parent, MAX_BUNDLES_READ)? {
            let dir = parent.join(&name);
            let file = dir.join(RECORD_FILE);
            if name.starts_with('.')
                || !w.fs.exists(&file)?
                || w.fs.exists(&dir.join(RECEIPT_FILE))?
            {
                continue;
            }
            let ours = read_raw(w, &file, &dir)
                .and_then(|raw| check(&raw, &[]))
                .is_ok_and(|v| {
                    v.commit == bundle.subject.head_commit
                        && v.tree_hash == bundle.subject.tree_hash
                });
            if ours {
                dirs.push(dir);
            }
        }
    }
    Ok(dirs)
}

/// One record: its logs, then the record, then the receipt checked and saved.
fn send_record(
    w: &World,
    plan: &Plan,
    dir: &Path,
    n: usize,
    pinned: &[TrustedKey],
) -> Result<String, String> {
    let file = dir.join(RECORD_FILE);
    let raw = read_raw(w, &file, dir)?;
    for (j, (rel, bytes)) in raw.logs.iter().enumerate() {
        let target = format!("{}/v1/logs/{}", plan.url, sha256_hex(bytes));
        let (status, body) = request(
            w,
            plan,
            &format!("r{n}-log{j}"),
            "PUT",
            Some(&dir.join(rel)),
            &target,
            LEDGER_TIMEOUT_SECS,
        )
        .map_err(|e| e.message().to_string())?;
        if status != 200 && status != 201 {
            return Err(format!(
                "log {rel} refused ({status}): {}",
                String::from_utf8_lossy(&body)
            ));
        }
    }
    let target = format!("{}/v1/records", plan.url);
    let (status, body) = request(
        w,
        plan,
        &format!("r{n}"),
        "POST",
        Some(&file),
        &target,
        LEDGER_TIMEOUT_SECS,
    )
    .map_err(|e| e.message().to_string())?;
    if status != 200 && status != 201 {
        return Err(format!(
            "refused ({status}): {}",
            String::from_utf8_lossy(&body)
        ));
    }
    let receipt_bytes = canonical_file(&body).map_err(|e| e.message().to_string())?;
    let r = check_receipt(&receipt_bytes, &raw.bytes, pinned)
        .map_err(|e| format!("the receipt does not check out: {e}"))?;
    w.fs.write_atomic(&dir.join(RECEIPT_FILE), &receipt_bytes, false)?;
    Ok(if r.pinned {
        format!("countersigned by pinned ledger key {}", r.ledger_key_id)
    } else {
        format!(
            "receipt from ledger key {}, which is not pinned, so it proves nothing yet",
            r.ledger_key_id
        )
    })
}

/// Asks the ledger for its own re-run of the bundle, waiting up to `secs`.
/// A re-run receipt that checks out replaces `receipt.json`, whatever it
/// says; the exit is 0 only when the re-run agreed.
fn wait_rerun(
    w: &World,
    plan: &Plan,
    bundle: &Attestation,
    bytes: &[u8],
    pinned: &[TrustedKey],
    secs: u64,
    first: Exit,
) -> Result<Exit, Stop> {
    let mut out = first.stdout;
    let target = format!(
        "{}/v1/records/{}/rerun?wait={secs}",
        plan.url,
        crate::digest::sha256_hex(bytes)
    );
    let (status, body) = request(
        w,
        plan,
        "rerun",
        "GET",
        None,
        &target,
        secs + LEDGER_TIMEOUT_SECS,
    )?;
    if status != 200 {
        let why = match status {
            202 => format!("the ledger had not finished re-running it after {secs}s"),
            404 => "the ledger does not re-run bundles from this repo".to_string(),
            _ => format!("the ledger answered HTTP {status}"),
        };
        out.push_str(&format!(
            "NOT RE-RUN: {why}; the run may still have been faked\n"
        ));
        return Ok(fail(out));
    }
    let receipt_bytes = canonical_file(&body)?;
    let checked = check_receipt(&receipt_bytes, bytes, pinned);
    let r = match checked {
        Ok(r) => r,
        Err(e) => {
            out.push_str(&format!(
                "INVALID: the ledger's re-run receipt does not check out: {e}\n"
            ));
            return Ok(fail(out));
        }
    };
    let file = plan.dir.join(RECEIPT_FILE);
    w.fs.write_atomic(&file, &receipt_bytes, false)
        .map_err(internal)?;
    out.push_str(&commit_run_receipt(
        w,
        plan,
        bundle,
        "ledger re-run receipt",
    ));
    Ok(rerun_verdict(out, &r, &file, bundle.result))
}

/// Strict when any ledger key is pinned; otherwise only checks the shape.
fn check_receipt(
    receipt_bytes: &[u8],
    doc: &[u8],
    pinned: &[TrustedKey],
) -> Result<Receipt, String> {
    if pinned.is_empty() {
        receipt::check_unpinned(receipt_bytes, doc)
    } else {
        receipt::check(receipt_bytes, doc, pinned)
    }
}

fn rerun_verdict(mut out: String, r: &Receipt, file: &Path, result: Verdict) -> Exit {
    let (outcome, reason) = r.rerun.clone().unwrap_or_default();
    out.push_str(&format!("re-run by the ledger: {outcome}: {reason}\n"));
    out.push_str(&format!(
        "ledger checked: {}\n",
        r.ledger_checked.join(", ")
    ));
    out.push_str(&format!(
        "ledger did not check: {}\n",
        r.not_checked.join(", ")
    ));
    out.push_str(&format!(
        "receipt: {} (the re-run receipt)\n",
        file.display()
    ));
    if r.re_ran() && r.pinned {
        // Agreement is about the result, which may be a failure: say which.
        out.push_str(&format!(
            "RE-RUN AGREES: the ledger ran the checks itself and also got {}\n",
            result.as_str().to_uppercase()
        ));
        return Exit {
            code: EXIT_PASS,
            stdout: out,
        };
    }
    if r.re_ran() {
        out.push_str(
            "warning: the re-run agrees, but the ledger key is not pinned, so it proves nothing\n",
        );
        return fail(out);
    }
    out.push_str("RE-RUN DOES NOT AGREE: the ledger could not reproduce this bundle\n");
    fail(out)
}

fn request(
    w: &World,
    plan: &Plan,
    name: &str,
    method: &str,
    body_file: Option<&Path>,
    url: &str,
    max_secs: u64,
) -> Result<(u16, Vec<u8>), Stop> {
    http::request(
        w,
        &http::Request {
            work: &plan.work,
            name,
            method,
            url,
            header: Some(&plan.header),
            body: body_file.map(|f| (f, "application/octet-stream")),
            max_secs,
            max_response: MAX_RECEIPT_BYTES,
        },
    )
}

fn canonical_file(body: &[u8]) -> Result<Vec<u8>, Stop> {
    let value: Value = serde_json::from_slice(body)
        .map_err(|e| Stop::Internal(format!("the ledger's receipt is not JSON: {e}")))?;
    let mut bytes = canonical_bytes(&value).map_err(Stop::Internal)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn rejected(what: &str, status: u16, body: &[u8]) -> Exit {
    let reason = serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .unwrap_or_else(|| String::from_utf8_lossy(body).chars().take(500).collect());
    fail(format!(
        "REJECTED: the ledger refused {what} (HTTP {status}): {reason}\n"
    ))
}

fn fail(stdout: String) -> Exit {
    Exit {
        code: EXIT_FAIL,
        stdout,
    }
}

fn accepted(url: &str, logs: usize, r: &Receipt, out: &Path) -> Exit {
    let mut s = format!("ok: sent the bundle and {logs} logs to {url}\n");
    s.push_str(&format!(
        "ok: receipt checked: entry {} in a log of {}, received {}, submitted as {:?}\n",
        r.leaf_index, r.tree_size, r.received_at, r.submitter
    ));
    if r.pinned {
        s.push_str(&format!(
            "ok: countersigned by pinned ledger key {}\n",
            r.ledger_key_id
        ));
    } else {
        s.push_str(&format!(
            "warning: ledger key {} is not pinned, so this receipt proves nothing yet; pin it with \
             --ledger-key or a {LEDGER_KEYS_FILE} file\n",
            r.ledger_key_id
        ));
    }
    s.push_str(&format!(
        "ledger checked: {}\n",
        r.ledger_checked.join(", ")
    ));
    s.push_str(&format!(
        "ledger did not check: {}\n",
        r.not_checked.join(", ")
    ));
    if !r.re_ran() {
        s.push_str(
            "not proven: that the run was not forged by something holding the agent's key\n",
        );
    }
    s.push_str(&format!("receipt: {}\n", out.display()));
    Exit {
        code: EXIT_PASS,
        stdout: s,
    }
}
