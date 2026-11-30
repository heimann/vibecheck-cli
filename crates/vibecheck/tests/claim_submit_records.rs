//! Claim `submit-sends-the-run-evidence-records` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use claims_common::{link_claim, Repo, LINK_TEST};
use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::{encode_public_key, key_id, sign, signing_key_from_seed};
use vibecheck_core::receipt::{ENTRY_SCHEMA, SCHEMA, TREE_HEAD_SCHEMA, WORDS};

const CHECKED: &[&str] = &[
    "canonical_form",
    "producer_signature",
    "outcome_recomputed",
    "logs_hashed",
];

/// The ledger's key, by seed, so this file names no signing crate.
const LEDGER_SEED: [u8; 32] = [7; 32];

fn signed(mut v: Value) -> Value {
    let k = &signing_key_from_seed(LEDGER_SEED);
    v["signature"] = json!({"alg": "ed25519", "key_id": key_id(&k.verifying_key()),
        "public_key": encode_public_key(&k.verifying_key()).trim_end(), "sig": ""});
    v["signature"]["sig"] = sign(k, &signing_bytes(&v).unwrap()).into();
    v
}

/// What a ledger that checks everything but re-runs nothing would return.
fn receipt(doc: &[u8]) -> Vec<u8> {
    let k = &signing_key_from_seed(LEDGER_SEED);
    let d: Value = serde_json::from_slice(doc).unwrap();
    let s = &d["subject"];
    let commit = s.get("commit").unwrap_or(&s["head_commit"]);
    let entry = json!({
        "schema": ENTRY_SCHEMA, "document_sha256": sha256_hex(doc), "document_schema": d["schema"],
        "producer_key_id": d["signature"]["key_id"], "submitter": "test",
        "received_at": "2026-11-29T00:00:00Z",
        "subject": {"repo": s["repo"], "commit": commit, "tree_hash": s["tree_hash"]},
        "ledger_checked": CHECKED,
        "not_checked": WORDS.iter().filter(|w| !CHECKED.contains(w)).collect::<Vec<_>>(),
    });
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

/// Answers every log upload and countersigns every document it is sent.
fn fake_ledger() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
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
            let reply = if line.starts_with("POST") {
                receipt(&body)
            } else {
                b"{}".to_vec()
            };
            let head = format!(
                "HTTP/1.1 201 Created\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&reply).unwrap();
        }
    });
    url
}

#[test]
fn submit_sends_the_runs_evidence_records_and_commits_their_receipts() {
    let r = Repo::new("submit-records", &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    let ledger = signing_key_from_seed([7; 32]);
    let key_text = format!(
        "{}\n",
        encode_public_key(&ledger.verifying_key()).trim_end()
    );
    r.write(&[(".git/ledger.pub", key_text.as_str())]);
    let url = fake_ledger();
    let head = r.out(&["rev-parse", "HEAD^"]);
    let bundle = format!(".vibecheck/out/{}/attestation.json", head.trim());
    let (code, text) = r.vc_env(
        &[
            "submit",
            &bundle,
            "--ledger",
            &url,
            "--ledger-key",
            ".git/ledger.pub",
        ],
        &[("VIBECHECK_LEDGER_TOKEN", "test-token")],
    );
    assert!(
        code == 0
            && text.contains("ok: record .vibecheck/evidence/names-link/")
            && text.contains("countersigned by pinned ledger key"),
        "CLAIM-FAILED: submit did not send the run's evidence record: {code}\n{text}"
    );
    let stored = r.out(&["ls-files", ".vibecheck/evidence/names-link"]);
    assert!(
        stored.lines().any(|l| l.ends_with("/receipt.json")),
        "CLAIM-FAILED: the record's receipt was not committed beside it:\n{stored}"
    );
    let (_, text) = r.vc(&[
        "gate",
        "--ledger-key",
        ".git/ledger.pub",
        "--require",
        "countersigned",
        "--json",
    ]);
    let v: Value =
        serde_json::from_str(text.lines().next().unwrap_or_default()).unwrap_or_default();
    let trust: Vec<&str> = v["claims"][0]["strengths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["trust"].as_str())
        .collect();
    assert!(
        trust.contains(&"countersigned"),
        "CLAIM-FAILED: the gate does not count the record as countersigned: {trust:?}\n{text}"
    );
}
