//! Claim `submit-commits-the-run-receipt` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use claims_common::{link_claim, Repo, LINK_TEST};
use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::{encode_public_key, key_id, sign, signing_key_from_seed};
use vibecheck_core::receipt::{ENTRY_SCHEMA, RERUN_ENTRY_SCHEMA, SCHEMA, TREE_HEAD_SCHEMA, WORDS};

const CHECKED: &[&str] = &[
    "canonical_form",
    "producer_signature",
    "outcome_recomputed",
    "logs_hashed",
];

/// The ledger's key, by seed, so this file names no signing crate.
const LEDGER_SEED: [u8; 32] = [7; 32];

/// Documents the fake ledger was sent, by hash, in order.
type Docs = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

fn signed(mut v: Value) -> Value {
    let k = &signing_key_from_seed(LEDGER_SEED);
    v["signature"] = json!({"alg": "ed25519", "key_id": key_id(&k.verifying_key()),
        "public_key": encode_public_key(&k.verifying_key()).trim_end(), "sig": ""});
    v["signature"]["sig"] = sign(k, &signing_bytes(&v).unwrap()).into();
    v
}

/// A receipt for `doc`: the first one (`rerun` false), or a re-run entry
/// that agreed and lists re_ran.
fn receipt(doc: &[u8], rerun: bool) -> Vec<u8> {
    let k = &signing_key_from_seed(LEDGER_SEED);
    let d: Value = serde_json::from_slice(doc).unwrap();
    let s = &d["subject"];
    let commit = s.get("commit").unwrap_or(&s["head_commit"]);
    let mut checked: Vec<&str> = CHECKED.to_vec();
    if rerun {
        checked.push("re_ran");
    }
    let mut entry = json!({
        "schema": if rerun { RERUN_ENTRY_SCHEMA } else { ENTRY_SCHEMA },
        "document_sha256": sha256_hex(doc), "document_schema": d["schema"],
        "producer_key_id": d["signature"]["key_id"], "submitter": "test",
        "received_at": "2026-11-29T00:00:00Z",
        "subject": {"repo": s["repo"], "commit": commit, "tree_hash": s["tree_hash"]},
        "ledger_checked": checked,
        "not_checked": WORDS.iter().filter(|w| !checked.contains(w)).collect::<Vec<_>>(),
    });
    if rerun {
        entry["rerun"] = json!({"outcome": "agrees", "reason": "same results",
            "differences": [], "finished_at": "2026-11-29T00:01:00Z", "not_rerun": [],
            "of_entry": 0, "started_at": "2026-11-29T00:00:30Z", "steps": [], "validate": null,
            "vibecheck_sha256": null, "worker_bundle_sha256": null, "worker_key_id": null});
    }
    let mut leaf = vec![0u8];
    leaf.extend(canonical_bytes(&entry).unwrap());
    let head = signed(
        json!({"schema": TREE_HEAD_SCHEMA, "ledger_id": key_id(&k.verifying_key()),
        "size": 1, "root": sha256_hex(&leaf), "issued_at": "2026-11-29T00:00:00Z"}),
    );
    let r = signed(json!({"schema": SCHEMA, "entry": entry,
        "inclusion_proof": {"leaf_index": 0, "tree_size": 1, "hashes": []}, "tree_head": head}));
    canonical_bytes(&r).unwrap()
}

/// Countersigns every document it is sent and re-runs the bundle (the first
/// document sent). It re-runs the records too only when `records` is true;
/// otherwise their re-run answer is 404, as from a ledger that re-ran only
/// the bundle.
fn fake_ledger(records: bool) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let docs: Docs = Arc::default();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut len = 0;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let path = line
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let (status, reply) = if line.starts_with("POST") {
                docs.lock().unwrap().push((sha256_hex(&body), body.clone()));
                ("201 Created", receipt(&body, false))
            } else if let Some(rest) = path.strip_prefix("/v1/records/") {
                let sha = rest.split('/').next().unwrap_or_default();
                let all = docs.lock().unwrap();
                let pos = all.iter().position(|(s, _)| s == sha);
                match pos {
                    Some(0) => ("200 OK", receipt(&all[0].1, true)),
                    Some(i) if records => ("200 OK", receipt(&all[i].1, true)),
                    _ => ("404 Not Found", b"{\"error\":\"no re-run\"}".to_vec()),
                }
            } else {
                ("201 Created", b"{}".to_vec())
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&reply).unwrap();
        }
    });
    url
}

/// Verifies a change, submits its bundle (with `--wait` when `wait`), and
/// returns the receipt path and the submit output.
fn submit(r: &Repo, wait: bool) -> (String, String) {
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    let ledger = signing_key_from_seed(LEDGER_SEED);
    let key_text = format!(
        "{}\n",
        encode_public_key(&ledger.verifying_key()).trim_end()
    );
    r.write(&[(".git/ledger.pub", key_text.as_str())]);
    let url = fake_ledger(true);
    let head = r.out(&["rev-parse", "HEAD^"]);
    let dir = format!(".vibecheck/out/{}", head.trim());
    let mut args = vec![
        "submit",
        dir.as_str(),
        "--ledger",
        &url,
        "--ledger-key",
        ".git/ledger.pub",
    ];
    if wait {
        args.extend(["--wait", "5"]);
    }
    let (code, said) = r.vc_env(&args, &[("VIBECHECK_LEDGER_TOKEN", "test-token")]);
    assert_eq!(code, 0, "the submit failed:\n{said}");
    (format!("{dir}/receipt.json"), said)
}

/// Whether a receipt's ledger lists re_ran among what it checked.
fn re_ran(receipt: &[u8]) -> bool {
    let v: Value = serde_json::from_slice(receipt).unwrap();
    v["entry"]["ledger_checked"]
        .as_array()
        .is_some_and(|c| c.iter().any(|w| w == "re_ran"))
}

/// The receipt saved in the working copy is the one committed at HEAD.
fn committed(r: &Repo, receipt: &str, said: &str) -> Vec<u8> {
    let tracked = r.out(&["ls-files", "--", receipt]);
    assert!(
        !tracked.trim().is_empty(),
        "CLAIM-FAILED: {receipt} was saved but never committed, so a clone has no receipt:\n{said}"
    );
    let dirty = r.out(&["status", "--porcelain", "--", receipt]);
    assert!(
        dirty.trim().is_empty(),
        "CLAIM-FAILED: the saved {receipt} is not the one committed: {dirty}\n{said}"
    );
    r.show(receipt)
}

#[test]
fn a_clone_carries_the_run_receipt() {
    let r = Repo::new("run-receipt", &[("row.html", "<span>Reading</span>\n")]);
    let (receipt, said) = submit(&r, false);
    let first = committed(&r, &receipt, &said);
    assert!(
        !re_ran(&first),
        "the first receipt should be the countersignature:\n{said}"
    );

    // With --wait the re-run receipt replaces it, and that one is committed.
    let r = Repo::new(
        "run-rerun-receipt",
        &[("row.html", "<span>Reading</span>\n")],
    );
    let (receipt, said) = submit(&r, true);
    let rerun = committed(&r, &receipt, &said);
    assert!(
        re_ran(&rerun),
        "CLAIM-FAILED: the committed receipt is not the ledger's re-run receipt:\n{said}"
    );
}
