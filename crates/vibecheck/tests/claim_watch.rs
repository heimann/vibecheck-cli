//! Claim `watch-registers-the-committed-key` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use vibecheck_core::keys::{encode_public_key, signing_key_from_seed};

const OWNER_TOKEN: &str = "vct_person_owner_0123456789abcdef";

/// What the fake team server was sent: (path, bearer token, body).
type Sent = Arc<Mutex<Vec<(String, String, Value)>>>;

/// Accepts a watch from the owner's token and refuses any other with 403.
fn fake_server() -> (String, Sent) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let sent: Sent = Arc::default();
    let seen = sent.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let (mut length, mut token) = (0usize, String::new());
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                let h = h.trim_end();
                if h.is_empty() {
                    break;
                }
                let lower = h.to_ascii_lowercase();
                if let Some(v) = lower.strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                if lower.starts_with("authorization: bearer ") {
                    token = h["authorization: bearer ".len()..].to_string();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let path = line
                .split_whitespace()
                .nth(1)
                .unwrap_or_default()
                .to_string();
            let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let owner = token == OWNER_TOKEN;
            seen.lock().unwrap().push((path, token, request));
            let (status, reply) = if owner {
                (
                    201,
                    json!({"watch": {"id": "w0123456789ab"}, "receipt": {}}),
                )
            } else {
                (
                    403,
                    json!({"error": "this person token lacks the owner scope; it can read, submit"}),
                )
            };
            let text = reply.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (url, sent)
}

fn key(seed: u8) -> String {
    encode_public_key(&signing_key_from_seed([seed; 32]).verifying_key())
        .trim_end()
        .to_string()
}

fn runtime_keys(seed: u8) -> String {
    format!(
        "version = 0\napp = \"box-office\"\n[[evidence_key]]\nenvironment = \"production\"\npublic_key = \"{}\"\n",
        key(seed)
    )
}

fn signed_in_as(r: &Repo, url: &str, token: &str) {
    let dir = r.home().join(".config/vibecheck");
    std::fs::create_dir_all(&dir).unwrap();
    let doc = json!({"schema": "vibecheck/credentials/v0", "servers": {url: {
        "expires_at": "2999-01-01T00:00:00Z", "kind": "person", "member": "octo",
        "scopes": ["owner", "read", "submit"], "team": "acme", "token": token, "token_id": "t1"}}});
    std::fs::write(dir.join("credentials.json"), doc.to_string()).unwrap();
}

#[test]
fn watch_registers_the_key_committed_on_the_branch_and_nothing_else() {
    let r = Repo::new("watch", &[("runtime-keys.toml", &runtime_keys(1))]);
    r.git(&[
        "remote",
        "add",
        "origin",
        "https://octo:s3cret@example.com/acme/box-office.git",
    ]);
    // On the working branch, a committed and an uncommitted other key.
    r.commit(&[("runtime-keys.toml", &runtime_keys(2))]);
    r.write(&[("runtime-keys.toml", &runtime_keys(3))]);
    let (url, sent) = fake_server();
    signed_in_as(&r, &url, OWNER_TOKEN);

    let (code, text) = r.vc(&["watch", "https://box-office.example/api/evidence"]);
    let all = sent.lock().unwrap().clone();
    let body = all
        .iter()
        .find(|(p, _, _)| p == "/v1/watches")
        .map(|(_, _, b)| b.clone())
        .unwrap_or(Value::Null);
    assert!(
        code == 0
            && body["public_key"] == json!(key(1))
            && body["environment"] == json!("production")
            && body["app"] == json!("box-office")
            && body["url"] == json!("https://box-office.example/api/evidence")
            && body["definitions"]["ref"] == json!("main")
            && body["definitions"]["repo"] == json!("https://example.com/acme/box-office.git")
            && body["interval_secs"] == json!(300)
            && text.contains("watching box-office"),
        "CLAIM-FAILED: watch did not register main's committed key, without the remote's \
         password (exit {code}): {body}\n{text}"
    );
    assert!(
        !body.to_string().contains("s3cret") && body.get("token").is_none(),
        "CLAIM-FAILED: the watch request carried a secret it was not given: {body}"
    );

    // An environment runtime-keys.toml has no key for: nothing is sent.
    let before = sent.lock().unwrap().len();
    let (code, text) = r.vc(&[
        "watch",
        "https://box-office.example/api/evidence",
        "--environment",
        "staging",
    ]);
    let after = sent.lock().unwrap().len();
    assert!(
        code != 0 && after == before && text.contains("staging"),
        "CLAIM-FAILED: a watch with no listed key was sent or not refused (exit {code}):\n{text}"
    );

    // Someone the team server refuses: REFUSED with its reason, non-zero.
    signed_in_as(&r, &url, "vct_person_member_0123456789abcdef");
    let (code, text) = r.vc(&["watch", "https://box-office.example/api/evidence"]);
    assert!(
        code != 0 && text.contains("REFUSED") && text.contains("owner scope"),
        "CLAIM-FAILED: a refused watch was not reported as refused (exit {code}):\n{text}"
    );
}
