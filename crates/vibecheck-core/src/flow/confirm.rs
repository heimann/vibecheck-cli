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
use crate::limits::{LEDGER_TIMEOUT_SECS, MAX_RECEIPT_BYTES};
use crate::receipt;
use crate::traits::World;

/// What the ledger said about one run.
pub struct Answer {
    pub countersigned: bool,
    /// One plain line: what the receipt says, or why it does not count.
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
        line: why.clone(),
        json: json!({"url": url, "bundle_sha256": sha, "countersigned": false, "why": why}),
    };
    if pinned.is_empty() {
        return Ok(refused(
            "no ledger key is pinned (~/.config/vibecheck/ledger_keys), so no receipt could count"
                .into(),
        ));
    }
    let (status, body) = fetch_receipt(w, &url, &sha)?;
    match status {
        200 => {}
        404 => {
            return Ok(refused(
                "the ledger has no receipt for this run: it was never sent with `vibecheck submit`"
                    .into(),
            ))
        }
        s => return Ok(refused(format!("the ledger answered HTTP {s}"))),
    }
    let bytes = serde_json::from_slice::<Value>(&body)
        .map_err(|e| e.to_string())
        .and_then(|v| canonical_bytes(&v))
        .map(|mut b| {
            b.push(b'\n');
            b
        });
    let r = match bytes.and_then(|b| receipt::check(&b, &run.bytes, &pinned)) {
        Ok(r) => r,
        Err(e) => {
            return Ok(refused(format!(
                "the ledger's receipt does not check out: {e}"
            )))
        }
    };
    if let Some(t) = team.filter(|t| *t != r.submitter) {
        return Ok(refused(format!(
            "the ledger received this run from team {:?}, not {t:?}",
            r.submitter
        )));
    }
    let line = format!(
        "ledger key {} received this run at {}, from team {:?}; it checked {}{}",
        r.ledger_key_id,
        r.received_at,
        r.submitter,
        r.ledger_checked.join(", "),
        if r.re_ran() {
            ""
        } else {
            "; it did not re-run the checks itself"
        }
    );
    Ok(Answer {
        countersigned: true,
        json: json!({
            "url": url, "bundle_sha256": sha, "countersigned": true,
            "ledger_key_id": r.ledger_key_id, "received_at": r.received_at,
            "submitter": r.submitter, "ledger_checked": r.ledger_checked,
            "not_checked": r.not_checked,
        }),
        line,
    })
}

/// `GET <url>/v1/records/<sha>/receipt`: the HTTP status and body.
fn fetch_receipt(w: &World, url: &str, sha: &str) -> Result<(u16, Vec<u8>), Stop> {
    let work = cache_dir(w)?.join(format!("confirm-{}", random_suffix(w)?));
    w.fs.create_dir_all(&work).map_err(internal)?;
    let got = request(
        w,
        &Request {
            work: &work,
            name: "receipt",
            method: "GET",
            url: &format!("{url}/v1/records/{sha}/receipt"),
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
