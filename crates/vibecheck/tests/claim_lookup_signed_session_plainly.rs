//! Claim `lookup-names-the-signed-session-plainly` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use serde_json::{json, Value};
use vibecheck_core::bundle::signing_bytes;
use vibecheck_core::keys::{
    decode_public_key, encode_public_key, key_id, sign, signing_key_from_seed,
};

const LEDGER_SEED: [u8; 32] = [7; 32];

/// Answers an agent login with a token and a session statement for the key
/// it was sent, signed with the ledger's key.
fn fake_ledger() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut length = 0usize;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                let h = h.trim_end().to_ascii_lowercase();
                if h.is_empty() {
                    break;
                }
                if let Some(v) = h.strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let text = answer(&request).to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 201 X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    url
}

fn answer(request: &Value) -> Value {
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
        let mut st = json!({"schema": "vibecheck/session/v0", "session_id": "s_8f01", "public_key": pk,
            "key_id": id, "team": "acme", "account": "octo", "kind": "agent",
            "issued_at": "2026-01-01T00:00:00.000Z", "expires_at": "2999-01-01T00:00:00.000Z",
            "ledger_id": lid, "signature": {"alg": "ed25519", "key_id": lid, "public_key": lpk, "sig": ""}});
        st["signature"]["sig"] = json!(sign(&ledger, &signing_bytes(&st).unwrap()));
        v["session"] = st;
    }
    v
}

fn run_by(text: &str) -> String {
    text.lines()
        .find(|l| l.contains("run by:"))
        .unwrap_or_default()
        .to_string()
}

#[test]
fn a_lookup_names_the_signed_in_session_and_whether_it_checked_out() {
    let r = Repo::new("lookup-session", &[("b.txt", "b\n")]);
    let url = fake_ledger();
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
    r.commit(&[("b.txt", "c\n")]);
    let (code, text) = r.vc(&["verify", "--base", "main", "--nothing-to-show", "text only"]);
    assert_eq!(code, 0, "{text}");
    let change = r.out(&["rev-parse", "HEAD^"]);
    let change = change.trim();

    // The ledger's key is not pinned: the session is named, but not as checked.
    let (code, text) = r.vc(&[change, "--offline"]);
    let line = run_by(&text);
    assert!(
        code == 0
            && line.contains("an agent for @octo on team acme")
            && line.contains("NOT checked")
            && !line.contains("s_8f01")
            && !line.contains("ledger")
            && !line.contains("no session given"),
        "CLAIM-FAILED: a run by a signed-in agent does not name its session as unchecked \
         (exit {code}): {line:?}\n{text}"
    );

    // Pinned: the same session now counts as checked.
    let ledger = signing_key_from_seed(LEDGER_SEED);
    let key = format!(
        "{}\n",
        encode_public_key(&ledger.verifying_key()).trim_end()
    );
    std::fs::write(r.home().join(".config/vibecheck/ledger_keys"), key).unwrap();
    let (code, text) = r.vc(&[change, "--offline", "--json"]);
    let v: Value =
        serde_json::from_str(text.lines().next().unwrap_or_default()).unwrap_or_default();
    let (_, plain) = r.vc(&[change, "--offline"]);
    let line = run_by(&plain);
    assert!(
        code == 0
            && line.contains("an agent for @octo on team acme")
            && !line.contains("s_8f01")
            && !line.contains("ledger")
            && !line.contains("NOT checked")
            && v["latest"]["signed_session"]["checked"] == json!(true),
        "CLAIM-FAILED: with the ledger's key pinned, the session is not shown as checked: \
         {line:?}\n{text}"
    );
}
