//! `vibecheck <commit> --ledger <url>`: asks the ledger whether it
//! countersigned the run that makes this code proven. The answer counts only
//! when the receipt checks out for that run's exact bytes under a pinned
//! ledger key (and, with `--ledger-team`, was sent by that team).

use serde_json::{json, Value};

use crate::bundle::canonical_bytes;
use crate::digest::sha256_hex;
use crate::flow::evidence::Run;
use crate::flow::http::{base_url, request, Request};
use crate::flow::submit::load_ledger_keys;
use crate::flow::{cache_dir, internal, random_suffix, Stop};
use crate::keys::TrustedKey;
use crate::limits::{LEDGER_TIMEOUT_SECS, MAX_RECEIPT_BYTES};
use crate::receipt;
use crate::traits::World;

/// What the ledger said about one run.
pub struct Answer {
    pub countersigned: bool,
    /// One plain line after the mark: what the receipts say, or why they do
    /// not count.
    pub line: String,
    pub json: Value,
}

/// Asks `ledger` for the receipt of `run`'s bundle and checks it. A server
/// that cannot be reached stops the command; it never counts as an answer.
pub fn confirm(w: &World, ledger: &str, team: Option<&str>, run: &Run) -> Result<Answer, Stop> {
    let url = base_url(ledger, "--ledger")?;
    let pinned = load_ledger_keys(w, &[])?;
    let sha = sha256_hex(&run.bytes);
    let refused = |why: String| Answer {
        countersigned: false,
        line: format!("NOT COUNTERSIGNED: {why}"),
        json: json!({"url": url, "bundle_sha256": sha, "countersigned": false, "why": why}),
    };
    if pinned.is_empty() {
        return Ok(refused(
            "no team server key is trusted here (vibecheck login saves it), so no receipt \
             could count"
                .into(),
        ));
    }
    let (status, body) = fetch_receipt(w, &url, &sha)?;
    match status {
        200 => {}
        404 => {
            return Ok(refused(
                "the team server has no receipt for this run: it was never sent with \
                 vibecheck submit"
                    .into(),
            ))
        }
        s => return Ok(refused(format!("the team server answered HTTP {s}"))),
    }
    let r = match checked(&body, &run.bytes, &pinned) {
        Ok(r) => r,
        Err(e) => {
            return Ok(refused(format!(
                "the team server's receipt does not check out: {e}"
            )))
        }
    };
    if let Some(t) = team.filter(|t| *t != r.submitter) {
        return Ok(refused(format!(
            "the team server received this run from team {}, not {t}",
            r.submitter
        )));
    }
    let rerun = rerun_of(w, &url, &sha, run, &pinned);
    // Only asked when there is no re-run: whether the team server re-runs
    // this repo at all. Unknown reads as it might.
    let reruns_repo = match rerun {
        None => crate::flow::login::fetch_reruns(w, &url)
            .map(|list| list.contains(&run.bundle.subject.repo)),
        Some(_) => None,
    };
    let (countersigned, line) = rerun_line(&r.submitter, rerun.as_ref(), reruns_repo);
    Ok(Answer {
        countersigned,
        json: json!({
            "url": url, "bundle_sha256": sha, "countersigned": countersigned,
            "ledger_key_id": r.ledger_key_id, "received_at": r.received_at,
            "submitter": r.submitter, "ledger_checked": r.ledger_checked,
            "not_checked": r.not_checked,
            "rerun": rerun.as_ref().map(|(outcome, _, _)| outcome),
        }),
        line,
    })
}

/// The re-run's own receipt, when the team server has one that checks out
/// for these bytes under a trusted key: its outcome, why, and whether it
/// agreed. Anything else, including no answer, is no re-run. The team server
/// appends a re-run entry itself, so its sender is the server ("ledger"),
/// not the team; the team is already pinned by the run's first receipt,
/// which names the same bytes.
fn rerun_of(
    w: &World,
    url: &str,
    sha: &str,
    run: &Run,
    pinned: &[TrustedKey],
) -> Option<(String, String, bool)> {
    fetch(w, url, &format!("{sha}/rerun?wait=0"))
        .ok()
        .filter(|(status, _)| *status == 200)
        .and_then(|(_, body)| checked(&body, &run.bytes, pinned).ok())
        .and_then(|rr| {
            let agrees = rr.re_ran();
            rr.rerun.map(|(outcome, why)| (outcome, why, agrees))
        })
}

/// Whether the run counts, and the line that says so, given its re-run.
fn rerun_line(
    team: &str,
    rerun: Option<&(String, String, bool)>,
    reruns_repo: Option<bool>,
) -> (bool, String) {
    let server = format!("team server {team}");
    match rerun {
        Some((_, _, true)) => (
            true,
            format!("COUNTERSIGNED and RE-RUN on {server}: it ran the checks itself and agrees"),
        ),
        Some((outcome, why, false)) if outcome == "disagrees" => (
            false,
            format!(
                "RE-RUN DISAGREES on {server}: it ran the checks itself and got another \
                 result: {why}"
            ),
        ),
        Some((_, why, false)) => (
            true,
            format!("COUNTERSIGNED by {server}; its re-run could not run: {why}"),
        ),
        None if reruns_repo == Some(false) => (
            true,
            format!(
                "COUNTERSIGNED by {server}, not re-run: it doesn't re-run checks for this repo"
            ),
        ),
        None => (
            true,
            format!("COUNTERSIGNED by {server}; it has not re-run the checks itself"),
        ),
    }
}

/// A receipt the team server sent, checked for `doc` under `pinned`.
fn checked(body: &[u8], doc: &[u8], pinned: &[TrustedKey]) -> Result<receipt::Receipt, String> {
    let v = serde_json::from_slice::<Value>(body).map_err(|e| e.to_string())?;
    let mut b = canonical_bytes(&v)?;
    b.push(b'\n');
    receipt::check(&b, doc, pinned)
}

/// `GET <url>/v1/records/<sha>/receipt`: the HTTP status and body.
fn fetch_receipt(w: &World, url: &str, sha: &str) -> Result<(u16, Vec<u8>), Stop> {
    fetch(w, url, &format!("{sha}/receipt"))
}

/// `GET <url>/v1/records/<rest>`: the HTTP status and body.
fn fetch(w: &World, url: &str, rest: &str) -> Result<(u16, Vec<u8>), Stop> {
    let work = cache_dir(w)?.join(format!("confirm-{}", random_suffix(w)?));
    w.fs.create_dir_all(&work).map_err(internal)?;
    let got = request(
        w,
        &Request {
            work: &work,
            name: "receipt",
            method: "GET",
            url: &format!("{url}/v1/records/{rest}"),
            header: None,
            body: None,
            max_secs: LEDGER_TIMEOUT_SECS,
            max_response: MAX_RECEIPT_BYTES,
        },
    );
    if let Err(e) = w.fs.remove_dir_all(&work) {
        w.proc.stderr_line(&format!(
            "vibecheck: warning: cannot remove {}: {e}",
            work.display()
        ));
    }
    got
}
