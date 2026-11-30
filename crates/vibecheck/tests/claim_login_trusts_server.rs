//! Claim `login-trusts-the-team-server-and-gate-asks-for-re-run` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use claims_common::{link_claim, Repo, LINK_TEST};
use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::{
    decode_public_key, encode_public_key, key_id, sign, signing_key_from_seed,
};
use vibecheck_core::receipt::{ENTRY_SCHEMA, RERUN_ENTRY_SCHEMA, SCHEMA, TREE_HEAD_SCHEMA, WORDS};

const LEDGER_SEED: [u8; 32] = [7; 32];
const OTHER_SEED: [u8; 32] = [9; 32];

/// Documents the fake team server was sent, by hash, in order.
type Docs = Arc<Mutex<Vec<(String, Vec<u8>)>>>;

fn signed(mut v: Value) -> Value {
    let k = &signing_key_from_seed(LEDGER_SEED);
    v["signature"] = json!({"alg": "ed25519", "key_id": key_id(&k.verifying_key()),
        "public_key": encode_public_key(&k.verifying_key()).trim_end(), "sig": ""});
    v["signature"]["sig"] = sign(k, &signing_bytes(&v).unwrap()).into();
    v
}

/// A receipt for `doc`, signed with the team server's key; a re-run entry
/// that agreed when `rerun`.
fn receipt(doc: &[u8], rerun: bool) -> Vec<u8> {
    let k = &signing_key_from_seed(LEDGER_SEED);
    let d: Value = serde_json::from_slice(doc).unwrap();
    let s = &d["subject"];
    let commit = s.get("commit").unwrap_or(&s["head_commit"]);
    let mut checked = vec![
        "canonical_form",
        "producer_signature",
        "outcome_recomputed",
        "logs_hashed",
    ];
    if rerun {
        checked.push("re_ran");
    }
    let mut entry = json!({
        "schema": if rerun { RERUN_ENTRY_SCHEMA } else { ENTRY_SCHEMA },
        "document_sha256": sha256_hex(doc), "document_schema": d["schema"],
        "producer_key_id": d["signature"]["key_id"], "submitter": "acme",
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

/// The answer to an agent login: a token and a session statement signed with
/// the team server's key.
fn login_answer(request: &Value) -> Value {
    let ledger = signing_key_from_seed(LEDGER_SEED);
    let lpk = encode_public_key(&ledger.verifying_key())
        .trim_end()
        .to_string();
    let lid = key_id(&ledger.verifying_key());
    let mut v = json!({"token": "vct_agent_0123456789abcdefghij", "token_id": "t1", "kind": "agent",
        "team": "acme", "member": "octo", "scopes": ["read", "submit"],
        "expires_at": "2999-01-01T00:00:00.000Z"});
    if let Some(pk) = request["session_public_key"].as_str() {
        let id = decode_public_key(pk).map(|k| k.key_id).unwrap_or_default();
        let mut st = json!({"schema": "vibecheck/session/v0", "session_id": "s_0123", "public_key": pk,
            "key_id": id, "team": "acme", "account": "octo", "kind": "agent",
            "issued_at": "2026-01-01T00:00:00.000Z", "expires_at": "2999-01-01T00:00:00.000Z",
            "ledger_id": lid, "signature": {"alg": "ed25519", "key_id": lid, "public_key": lpk, "sig": ""}});
        st["signature"]["sig"] = json!(sign(&ledger, &signing_bytes(&st).unwrap()));
        v["session"] = st;
    }
    v
}

/// A team server that signs in an agent, gives `key_seed`'s public key at
/// /v1/key, countersigns what it is sent, and re-runs every document.
fn fake_server(key_seed: [u8; 32]) -> String {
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
            let (status, reply) = if path.starts_with("/v1/login/") {
                let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                (
                    "201 Created",
                    login_answer(&request).to_string().into_bytes(),
                )
            } else if path == "/v1/key" {
                let k = signing_key_from_seed(key_seed).verifying_key();
                let v = json!({"alg": "ed25519", "key_id": key_id(&k),
                    "public_key": encode_public_key(&k).trim_end()});
                ("200 OK", v.to_string().into_bytes())
            } else if path == "/v1/records" {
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
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&reply);
        }
    });
    url
}

fn login(r: &Repo, url: &str) -> (i32, String) {
    r.vc_env(
        &["login", "--server", url, "--team", "acme", "--github-token"],
        &[("GH_TOKEN", "gho_fake_github_token_123")],
    )
}

fn trusted(r: &Repo) -> String {
    std::fs::read_to_string(r.home().join(".config/vibecheck/ledger_keys")).unwrap_or_default()
}

#[test]
fn login_trusts_the_team_server_and_plain_gate_asks_for_its_re_run() {
    let r = Repo::new("login-trust", &[("row.html", "<span>Reading</span>\n")]);
    let url = fake_server(LEDGER_SEED);
    let (code, text) = login(&r, &url);
    let key = encode_public_key(&signing_key_from_seed(LEDGER_SEED).verifying_key())
        .trim_end()
        .to_string();
    assert!(
        code == 0 && trusted(&r).contains(&key),
        "CLAIM-FAILED: login did not save the team server's key (exit {code}):\n{text}"
    );

    // A change with a claim, run here: self-signed only.
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    let (gate, text) = r.vc(&["gate"]);
    assert!(
        gate != 0 && text.contains("requiring re-run"),
        "CLAIM-FAILED: plain gate, signed in, did not require the team server's re-run \
         (exit {gate}):\n{text}"
    );
    let (gate, text) = r.vc(&["gate", "--require", "self-signed"]);
    assert!(
        gate == 0,
        "CLAIM-FAILED: --require self-signed no longer chooses the level (exit {gate}):\n{text}"
    );

    // Sent and re-run by the team server: plain gate is now ready, with no flags.
    let head = r.out(&["rev-parse", "HEAD^"]);
    let bundle = format!(".vibecheck/out/{}/attestation.json", head.trim());
    let (code, text) = r.vc(&["submit", &bundle, "--ledger", &url, "--wait", "5"]);
    assert_eq!(code, 0, "{text}");
    let (gate, text) = r.vc(&["gate"]);
    assert!(
        gate == 0 && text.contains("requiring re-run"),
        "CLAIM-FAILED: plain gate is not ready after the team server re-ran the run \
         (exit {gate}):\n{text}"
    );
}

#[test]
fn a_server_key_that_did_not_sign_the_session_is_not_trusted() {
    let r = Repo::new("login-trust-mismatch", &[("b.txt", "b\n")]);
    let url = fake_server(OTHER_SEED);
    let (code, text) = login(&r, &url);
    let other = encode_public_key(&signing_key_from_seed(OTHER_SEED).verifying_key())
        .trim_end()
        .to_string();
    assert!(
        code == 0 && !trusted(&r).contains(&other) && text.contains("not saved"),
        "CLAIM-FAILED: login trusted a key that did not sign its session (exit {code}):\n{text}"
    );
}
