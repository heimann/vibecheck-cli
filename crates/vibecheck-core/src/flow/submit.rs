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
use crate::flow::evidence::OUT_DIR;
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
/// How long plain `vibecheck submit` waits for the team server's re-run.
pub const DEFAULT_WAIT_SECS: u64 = 1800;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitArgs {
    /// `attestation.json` or the directory holding it; default the run of
    /// the change at HEAD (vibecheck's own commits skipped).
    pub bundle: Option<PathBuf>,
    /// Base URL of the team server; default the one this machine is signed
    /// in to, and then submit waits for its re-run.
    pub ledger: Option<String>,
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
    let (url, wait_secs) = match &args.ledger {
        Some(given) => (base_url(given, "--ledger")?, args.wait_secs),
        None => (
            login::signed_in_server(w)?,
            Some(args.wait_secs.unwrap_or(DEFAULT_WAIT_SECS)),
        ),
    };
    let token = login::token_for(w, &url)?;
    let pinned = load_ledger_keys(w, &args.ledger_key_files)?;
    let cwd = w.fs.current_dir().map_err(internal)?;
    let file = match &args.bundle {
        Some(b) => bundle_file(&absolute(&cwd, b)?),
        None => change_run(w, &cwd)?,
    };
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
        wait_secs,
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

/// The run of the change at HEAD, past vibecheck's own commits
/// (`change_of`): the run's record, a review, the team server's signatures.
fn change_run(w: &World, cwd: &Path) -> Result<PathBuf, Stop> {
    let repo = w.git.repo_root(cwd).map_err(Stop::Usage)?;
    let line = crate::flow::change_of(w, &repo, "HEAD").map_err(Stop::Usage)?;
    let change = line
        .last()
        .ok_or_else(|| Stop::Usage("no change to send: pass the run's directory".into()))?;
    let file = repo.join(OUT_DIR).join(&change.id).join(BUNDLE_FILE);
    if !w.fs.exists(&file).map_err(internal)? {
        return Err(Stop::Usage(format!(
            "no run of {} here yet: run vibecheck first",
            crate::flow::change_name(change)
        )));
    }
    Ok(file)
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
        return Ok(rejected("the run", status, &body));
    }
    let receipt_bytes = canonical_file(&body)?;
    let checked = check_receipt(&receipt_bytes, bytes, pinned);
    let r = match checked {
        Ok(r) => r,
        Err(e) => {
            return Ok(fail(format!(
                "INVALID: the team server's signature does not check out: {e}\n"
            )))
        }
    };
    let out = plan.dir.join(RECEIPT_FILE);
    w.fs.write_atomic(&out, &receipt_bytes, false)
        .map_err(internal)?;
    let mut exit = accepted(&plan.url, &r, plan.wait_secs.is_some());
    let (said, sent) = send_records(w, plan, bundle, pinned);
    exit.stdout.push_str(&said);
    let wait = match plan.wait_secs {
        Some(_) if !reruns_repo(w, plan, bundle, &mut exit.stdout) => {
            if !r.pinned {
                exit.code = EXIT_FAIL;
            }
            None
        }
        wait => wait,
    };
    if let Some(secs) = wait {
        exit = wait_rerun(w, plan, bundle, bytes, pinned, secs, exit)?;
        if exit.code == EXIT_PASS {
            exit.stdout.push_str(&rerun_records(w, plan, &sent, pinned));
        }
    }
    let mut files = vec![out];
    files.extend(sent);
    exit.stdout
        .push_str(&commit_receipts(w, plan, bundle, &files));
    Ok(exit)
}

/// Commits every receipt this submit saved (the run's and its claim
/// records'), in one commit named for the change, so a clone carries them.
/// A run outside the repo, or a commit that fails, is reported; it never
/// changes the exit code.
fn commit_receipts(w: &World, plan: &Plan, bundle: &Attestation, files: &[PathBuf]) -> String {
    let warn = |e: &str| {
        format!("warning: the team server's signatures were saved but not committed: {e}\n")
    };
    let repo = match w.fs.current_dir().and_then(|cwd| w.git.repo_root(&cwd)) {
        Ok(repo) => repo,
        Err(e) => return warn(&e),
    };
    if !files.iter().all(|f| f.starts_with(repo.join(".vibecheck"))) {
        return warn(&format!(
            "{} is not under this repo's .vibecheck/",
            plan.dir.display()
        ));
    }
    let head = &bundle.subject.head_commit;
    let short = head.get(..7).unwrap_or_default();
    let subject = w
        .git
        .commit_info(&repo, head)
        .map(|c| c.subject)
        .unwrap_or_default();
    let message = format!("vibecheck: team server signatures for {short} {subject}");
    match w.git.commit_proof(&repo, files, message.trim_end()) {
        Ok(_) => format!("Committed the team server's signatures for {short} \"{subject}\".\n"),
        Err(e) => warn(&e),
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
            .and_then(|repo| run_records(w, &repo, bundle));
    let dirs = match found {
        Ok(dirs) => dirs,
        Err(e) => {
            return (
                format!("warning: the claim records were not sent: {e}\n"),
                Vec::new(),
            )
        }
    };
    let mut out = String::new();
    let (mut saved, mut trusted) = (Vec::new(), 0);
    for (i, dir) in dirs.iter().enumerate() {
        match send_record(w, plan, dir, i, pinned) {
            Ok(pinned) => {
                trusted += usize::from(pinned);
                saved.push(dir.clone());
            }
            Err(e) => out.push_str(&format!(
                "warning: the record for claim {} was not countersigned: {e}\n",
                claim_of(dir)
            )),
        }
    }
    if trusted > 0 {
        out.push_str(&format!("{} countersigned.\n", records(trusted)));
    }
    if saved.len() > trusted {
        out.push_str(&format!(
            "warning: {} sent, but the team server's key is not trusted here, so that proves nothing yet\n",
            records(saved.len() - trusted)
        ));
    }
    (out, saved)
}

/// The claim a record's directory (`.vibecheck/evidence/<claim>/<sha>`) is for.
fn claim_of(dir: &Path) -> String {
    dir.parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default()
}

fn records(n: usize) -> String {
    match n {
        1 => "1 claim record".to_string(),
        n => format!("{n} claim records"),
    }
}

/// After the ledger's re-run of the bundle agreed: asks for each sent
/// record's own re-run receipt and, when it checks out under a pinned key and
/// says re_ran, saves it as the record's receipt.json and commits it. The
/// gate counts a record as re-run only by its own receipt. A record the
/// ledger did not re-run keeps the receipt it has; nothing here changes the
/// exit code.
fn rerun_records(w: &World, plan: &Plan, dirs: &[PathBuf], pinned: &[TrustedKey]) -> String {
    let mut out = String::new();
    let mut re_ran = 0;
    for (i, dir) in dirs.iter().enumerate() {
        match rerun_record(w, plan, dir, i, pinned) {
            Ok(true) => re_ran += 1,
            // The team server re-ran the whole run, not this record on its own.
            Ok(false) => {}
            Err(e) => out.push_str(&format!(
                "warning: the record for claim {} keeps its countersignature only: {e}\n",
                claim_of(dir)
            )),
        }
    }
    if re_ran > 0 {
        out.push_str(&format!("{} re-run on the team server.\n", records(re_ran)));
    }
    out
}

fn rerun_record(
    w: &World,
    plan: &Plan,
    dir: &Path,
    n: usize,
    pinned: &[TrustedKey],
) -> Result<bool, String> {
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
    if status == 404 {
        return Ok(false);
    }
    if status != 200 {
        return Err(format!("the team server answered HTTP {status}"));
    }
    let receipt_bytes = canonical_file(&body).map_err(|e| e.message().to_string())?;
    let r = receipt::check(&receipt_bytes, &raw.bytes, pinned)
        .map_err(|e| format!("its re-run receipt does not check out: {e}"))?;
    if !r.re_ran() {
        return Err("its re-run receipt does not say re_ran".into());
    }
    w.fs.write_atomic(&dir.join(RECEIPT_FILE), &receipt_bytes, false)?;
    Ok(true)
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
) -> Result<bool, String> {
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
    Ok(r.pinned)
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
            202 => format!("it had not finished after {} minutes", secs.div_ceil(60)),
            404 => "the team server does not re-run this repo".to_string(),
            _ => format!("the team server answered HTTP {status}"),
        };
        out.push_str(&format!(
            "NOT RE-RUN: {why}; the checks may not really have run\n"
        ));
        return Ok(fail(out));
    }
    let receipt_bytes = canonical_file(&body)?;
    let checked = check_receipt(&receipt_bytes, bytes, pinned);
    let r = match checked {
        Ok(r) => r,
        Err(e) => {
            out.push_str(&format!(
                "INVALID: the team server's re-run signature does not check out: {e}\n"
            ));
            return Ok(fail(out));
        }
    };
    w.fs.write_atomic(&plan.dir.join(RECEIPT_FILE), &receipt_bytes, false)
        .map_err(internal)?;
    Ok(rerun_verdict(out, &r, bundle.result))
}

/// Whether to wait for the team server's re-run of this run: false only when
/// it says now, at `GET /v1/rerun`, that it does not re-run the run's repo,
/// and the login did not see it re-run that repo before. Then says so in one
/// line: the run is countersigned and was not re-run. An unknown answer
/// waits, as before, and never reads as "does not re-run".
fn reruns_repo(w: &World, plan: &Plan, bundle: &Attestation, out: &mut String) -> bool {
    let repo = &bundle.subject.repo;
    let Some(now) = login::fetch_reruns(w, &plan.url) else {
        return true;
    };
    if now.contains(repo) {
        return true;
    }
    let before = login::load(w)
        .ok()
        .and_then(|all| all.get(&plan.url).and_then(|s| s.reruns.clone()));
    if before.is_some_and(|b| b.contains(repo)) {
        out.push_str(
            "warning: the team server re-ran this repo when you signed in and now says it \
             does not; waiting for its re-run anyway (vibecheck login again to accept that)\n",
        );
        return true;
    }
    out.push_str(
        "Not re-run: this team server does not re-run checks for this repo, so the run is \
         countersigned, not re-run.\n",
    );
    false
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

fn rerun_verdict(mut out: String, r: &Receipt, result: Verdict) -> Exit {
    if r.re_ran() && r.pinned {
        // Agreement is about the result, which may be a failure: say which.
        let got = match result {
            Verdict::Pass => "PASSED",
            Verdict::Fail => "FAILED",
        };
        out.push_str(&format!(
            "RE-RUN AGREES: the team server ran the checks itself and also got {got}\n"
        ));
        return Exit {
            code: EXIT_PASS,
            stdout: out,
        };
    }
    if r.re_ran() {
        out.push_str(
            "warning: the team server's re-run agrees, but its key is not trusted here, so that proves nothing\n",
        );
        return fail(out);
    }
    let (_, reason) = r.rerun.clone().unwrap_or_default();
    out.push_str(&format!(
        "RE-RUN DOES NOT AGREE: the team server could not reproduce this run: {reason}\n"
    ));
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
        "REJECTED: the team server refused {what} (HTTP {status}): {reason}\n"
    ))
}

fn fail(stdout: String) -> Exit {
    Exit {
        code: EXIT_FAIL,
        stdout,
    }
}

fn accepted(url: &str, r: &Receipt, waiting: bool) -> Exit {
    let mut s = format!("Sent to team server {} at {url}", r.submitter);
    if r.pinned {
        s.push_str(": countersigned.\n");
    } else {
        s.push_str(&format!(
            ".\nwarning: the team server's key is not trusted here, so its countersignature \
             proves nothing yet; run vibecheck login, or pass --ledger-key (it saves to {LEDGER_KEYS_FILE})\n"
        ));
    }
    if !waiting && !r.re_ran() {
        s.push_str(
            "not proven: that the checks really ran; countersigned shows only that the team \
             server received the run. Plain vibecheck submit waits for its re-run.\n",
        );
    }
    Exit {
        code: EXIT_PASS,
        stdout: s,
    }
}
