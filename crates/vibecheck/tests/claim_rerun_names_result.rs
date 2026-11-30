//! Claim `rerun-agreement-names-the-result` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use claims_common::Repo;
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

/// A receipt for `doc`: the first one, or a re-run entry that agreed.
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

/// Countersigns what it is sent and says its re-run of the bundle agreed.
fn fake_ledger() -> String {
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
            let path = line.split_whitespace().nth(1).unwrap_or_default();
            let (status, reply) = if line.starts_with("POST") {
                docs.lock().unwrap().push((sha256_hex(&body), body.clone()));
                ("201 Created", receipt(&body, false))
            } else if let Some(rest) = path.strip_prefix("/v1/records/") {
                let sha = rest.split('/').next().unwrap_or_default();
                let all = docs.lock().unwrap();
                match all.iter().position(|(s, _)| s == sha) {
                    Some(i) => ("200 OK", receipt(&all[i].1, true)),
                    None => ("404 Not Found", b"{\"error\":\"no re-run\"}".to_vec()),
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

/// Verifies a change whose one check exits `check`, submits it with --wait,
/// and returns the line that says whether the ledger's re-run agreed.
fn agreed_line(name: &str, check: &str) -> (String, String) {
    let r = Repo::new(name, &[("b.txt", "b\n")]);
    let config = format!(
        "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\n\
         run = \"{check}\"\nrequired = true\n"
    );
    r.commit(&[("vibecheck.toml", &config)]);
    r.vc(&[
        "verify",
        "--base",
        "main",
        "--nothing-to-show",
        "config only",
    ]);
    let ledger = signing_key_from_seed(LEDGER_SEED);
    let key_text = format!(
        "{}\n",
        encode_public_key(&ledger.verifying_key()).trim_end()
    );
    r.write(&[(".git/ledger.pub", key_text.as_str())]);
    let url = fake_ledger();
    let head = r.out(&["rev-parse", "HEAD^"]);
    let bundle = format!(".vibecheck/out/{}/attestation.json", head.trim());
    let (_, text) = r.vc_env(
        &[
            "submit",
            &bundle,
            "--ledger",
            &url,
            "--ledger-key",
            ".git/ledger.pub",
            "--wait",
            "5",
        ],
        &[("VIBECHECK_LEDGER_TOKEN", "test-token")],
    );
    let line = text
        .lines()
        .find(|l| l.starts_with("RE-RUN AGREES"))
        .unwrap_or_default()
        .to_string();
    (line, text)
}

#[test]
fn an_agreeing_re_run_says_which_result_it_agreed_on() {
    let (line, text) = agreed_line("rerun-fail", "false");
    assert!(
        line.contains("FAIL") && !line.contains("PASS"),
        "CLAIM-FAILED: the ledger agreed with a failing run, but the line does not say FAIL: \
         {line:?}\n{text}"
    );
    let (line, text) = agreed_line("rerun-pass", "true");
    assert!(
        line.contains("PASS") && !line.contains("FAIL"),
        "CLAIM-FAILED: the ledger agreed with a passing run, but the line does not say PASS: \
         {line:?}\n{text}"
    );
}
