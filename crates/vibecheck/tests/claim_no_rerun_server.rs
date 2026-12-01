//! Claim `a-team-server-that-never-re-runs-is-countersigned-not-re-run` (claims.toml).
#![allow(
    clippy::unwrap_used,
    clippy::let_underscore_must_use,
    clippy::too_many_lines
)]
mod claims_common;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use claims_common::{link_claim, Repo, LINK_TEST};
use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::{
    decode_public_key, encode_public_key, key_id, sign, signing_key_from_seed,
};
use vibecheck_core::receipt::{ENTRY_SCHEMA, RERUN_ENTRY_SCHEMA, SCHEMA, TREE_HEAD_SCHEMA, WORDS};

const REPO: &str = "https://example.com/acme/shop.git";

const LEDGER_SEED: [u8; 32] = [7; 32];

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
fn receipt(doc: &[u8], rerun: Option<&str>) -> Vec<u8> {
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
    if rerun == Some("agrees") {
        checked.push("re_ran");
    }
    let mut entry = json!({
        "schema": if rerun.is_some() { RERUN_ENTRY_SCHEMA } else { ENTRY_SCHEMA },
        "document_sha256": sha256_hex(doc), "document_schema": d["schema"],
        "producer_key_id": d["signature"]["key_id"], "submitter": "acme",
        "received_at": "2026-11-29T00:00:00Z",
        "subject": {"repo": s["repo"], "commit": commit, "tree_hash": s["tree_hash"]},
        "ledger_checked": checked,
        "not_checked": WORDS.iter().filter(|w| !checked.contains(w)).collect::<Vec<_>>(),
    });
    if let Some(outcome) = rerun {
        entry["submitter"] = json!("ledger");
        entry["rerun"] = json!({"outcome": outcome, "reason": "a check failed in the re-run",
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

/// How the fake team server answers about re-runs: "never" (re-runs off),
/// "unknown" (GET /v1/rerun fails) or "disagrees" (it re-runs REPO and gets
/// another result).
fn fake_server(mode: &'static str) -> String {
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
                let k = signing_key_from_seed(LEDGER_SEED).verifying_key();
                let v = json!({"alg": "ed25519", "key_id": key_id(&k),
                    "public_key": encode_public_key(&k).trim_end()});
                ("200 OK", v.to_string().into_bytes())
            } else if path == "/v1/rerun" {
                let v = match mode {
                    "never" => {
                        json!({"enabled": false, "repos": [], "running": null, "queued": []})
                    }
                    "disagrees" => {
                        json!({"enabled": true, "repos": [REPO], "running": null, "queued": []})
                    }
                    _ => json!({"error": "down"}),
                };
                let status = if mode == "unknown" {
                    "500 Internal Server Error"
                } else {
                    "200 OK"
                };
                (status, v.to_string().into_bytes())
            } else if path == "/v1/records" {
                docs.lock().unwrap().push((sha256_hex(&body), body.clone()));
                ("201 Created", receipt(&body, None))
            } else if let Some(rest) = path.strip_prefix("/v1/records/") {
                let sha = rest.split('/').next().unwrap_or_default();
                let all = docs.lock().unwrap();
                match all.iter().position(|(s, _)| s == sha) {
                    Some(i) if mode == "disagrees" && rest.contains("/rerun") => {
                        ("200 OK", receipt(&all[i].1, Some("disagrees")))
                    }
                    _ => ("404 Not Found", b"{\"error\":\"no re-run\"}".to_vec()),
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

/// A signed-in agent's repo with a passing run of a change with a claim.
fn signed_in_with_a_run(name: &str, mode: &'static str) -> (Repo, String) {
    let r = Repo::new(name, &[("row.html", "<span>Reading</span>\n")]);
    r.git(&["remote", "add", "origin", REPO]);
    let url = fake_server(mode);
    let (code, text) = r.vc_env(
        &[
            "login",
            "--server",
            &url,
            "--team",
            "acme",
            "--github-token",
        ],
        &[("GH_TOKEN", "gho_fake_github_token_123")],
    );
    assert_eq!(code, 0, "{text}");
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    (r, text)
}

/// Every claim record committed in the repo, by path.
fn records(r: &Repo) -> Vec<PathBuf> {
    let root = r.home().parent().unwrap().join("repo/.vibecheck/evidence");
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else if p.ends_with("record.json") {
                out.push(p);
            }
        }
    }
    out
}

#[test]
fn a_server_that_never_re_runs_gives_a_countersigned_run_that_the_gate_accepts() {
    let (r, _) = signed_in_with_a_run("never-rerun", "never");
    let (code, text) = r.vc(&["submit"]);
    assert!(
        code == 0 && text.contains("countersigned, not re-run") && !text.contains("NOT RE-RUN"),
        "CLAIM-FAILED: submit to a team server that never re-runs did not end well, \
         saying countersigned, not re-run (exit {code}):\n{text}"
    );
    let (gate, text) = r.vc(&["gate"]);
    assert!(
        gate == 0 && text.contains("requiring countersigned, not re-run") && text.contains(REPO),
        "CLAIM-FAILED: the gate, signed in to a team server that never re-runs, was not \
         ready on its countersignature, saying so (exit {gate}):\n{text}"
    );

    // A record whose re-run disagreed never counts as countersigned.
    let record = records(&r).into_iter().next().unwrap();
    let bytes = std::fs::read(&record).unwrap();
    let mut disagreed = receipt(&bytes, Some("disagrees"));
    disagreed.push(b'\n');
    std::fs::write(record.with_file_name("receipt.json"), disagreed).unwrap();
    r.git(&["add", "-Af", ".vibecheck"]);
    r.git(&["commit", "-qm", "a re-run that disagreed"]);
    let (gate, text) = r.vc(&["gate", "--require", "countersigned"]);
    assert!(
        gate != 0,
        "CLAIM-FAILED: a record whose re-run disagreed counted as countersigned \
         (exit {gate}):\n{text}"
    );
}

#[test]
fn an_unknown_answer_or_a_disagreeing_re_run_still_fails() {
    // The server cannot say whether it re-runs: submit waits as before.
    let (r, _) = signed_in_with_a_run("unknown-rerun", "unknown");
    let (code, text) = r.vc(&["submit"]);
    assert!(
        code != 0 && text.contains("NOT RE-RUN") && !text.contains("not re-run:"),
        "CLAIM-FAILED: an unknown re-run answer read as does not re-run (exit {code}):\n{text}"
    );
    let (gate, text) = r.vc(&["gate"]);
    assert!(
        gate != 0 && text.contains("requiring re-run"),
        "CLAIM-FAILED: with an unknown re-run answer the gate lowered its bar (exit {gate}):\n{text}"
    );

    // It re-runs this repo and disagrees: submit and the gate fail.
    let (r, _) = signed_in_with_a_run("disagree-rerun", "disagrees");
    let (code, text) = r.vc(&["submit"]);
    assert!(
        code != 0,
        "CLAIM-FAILED: a re-run that disagreed passed submit (exit {code}):\n{text}"
    );
    let (gate, text) = r.vc(&["gate"]);
    assert!(
        gate != 0 && text.contains("requiring re-run"),
        "CLAIM-FAILED: the gate was ready after a re-run that disagreed (exit {gate}):\n{text}"
    );
}
