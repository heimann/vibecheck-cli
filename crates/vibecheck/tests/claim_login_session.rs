//! Claim `agent-session-signs-what-it-makes` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::keys::{
    decode_public_key, encode_public_key, key_id, sign, signing_key_from_seed, verify,
};

const LEDGER_SEED: [u8; 32] = [7; 32];

/// A ledger stand-in that answers an agent login with a token and, for the
/// session key it was sent, a statement signed with the ledger's key.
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
        let mut st = json!({"schema": "vibecheck/session/v0", "session_id": "s_0123", "public_key": pk,
            "key_id": id, "team": "acme", "account": "octo", "kind": "agent",
            "issued_at": "2026-01-01T00:00:00.000Z", "expires_at": "2999-01-01T00:00:00.000Z",
            "ledger_id": lid, "signature": {"alg": "ed25519", "key_id": lid, "public_key": lpk, "sig": ""}});
        st["signature"]["sig"] = json!(sign(&ledger, &signing_bytes(&st).unwrap()));
        v["session"] = st;
    }
    v
}

fn login(r: &Repo, url: &str) -> (i32, String) {
    r.vc_env(
        &["login", "--server", url, "--team", "acme", "--github-token"],
        &[("GH_TOKEN", "gho_fake_github_token_123")],
    )
}

fn committed_bundle(r: &Repo) -> Option<Value> {
    let tracked = r.out(&["ls-files", ".vibecheck"]);
    let path = tracked.lines().find(|f| f.ends_with("attestation.json"))?;
    serde_json::from_slice(&r.show(path)).ok()
}

/// The session id, when the bundle's session block is the fake ledger's
/// statement and its key signed the bundle (without both signatures), and
/// the producer signature covers the block. Checked here from scratch.
fn session_of(b: &Value) -> Option<String> {
    let st = &b["session"]["statement"];
    let ledger = signing_key_from_seed(LEDGER_SEED).verifying_key();
    verify(
        &ledger,
        &signing_bytes(st).ok()?,
        st["signature"]["sig"].as_str()?,
    )
    .ok()?;
    let key = decode_public_key(st["public_key"].as_str()?).ok()?;
    if key.key_id == b["signature"]["key_id"].as_str()? {
        return None;
    }
    let mut unsigned = b.clone();
    unsigned.as_object_mut()?.remove("signature");
    unsigned["session"].as_object_mut()?.remove("sig");
    let message = canonical_bytes(&unsigned).ok()?;
    verify(&key.key, &message, b["session"]["sig"].as_str()?).ok()?;
    let producer = decode_public_key(b["signature"]["public_key"].as_str()?).ok()?;
    verify(
        &producer.key,
        &signing_bytes(b).ok()?,
        b["signature"]["sig"].as_str()?,
    )
    .ok()?;
    st["session_id"].as_str().map(str::to_string)
}

/// A repo whose agent signed in with a session. Returns the session key
/// file and its text.
fn signed_in(name: &str) -> (Repo, std::path::PathBuf, String) {
    let r = Repo::new(name, &[("b.txt", "b\n")]);
    let url = fake_ledger();
    let (code, text) = login(&r, &url);
    let dir = r.home().join(".config/vibecheck");
    let key_file = dir.join("session_key");
    let mode = {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(&key_file)
            .map(|m| m.permissions().mode() & 0o777)
            .ok()
    };
    assert!(
        code == 0 && mode == Some(0o600) && dir.join("session.json").exists(),
        "CLAIM-FAILED: an agent login kept no private session key (exit {code}, mode {mode:?}):\n{text}"
    );
    let key_text = std::fs::read_to_string(&key_file)
        .unwrap()
        .trim()
        .to_string();
    let credentials = std::fs::read_to_string(dir.join("credentials.json")).unwrap();
    assert!(
        !credentials.contains(&key_text),
        "CLAIM-FAILED: the session key is in credentials.json"
    );
    (r, key_file, key_text)
}

fn check_config(run: &str) -> String {
    format!(
        "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"ok\"\nkind = \"test\"\n\
         run = \"{run}\"\nrequired = true\n"
    )
}

#[test]
fn an_agent_session_signs_the_proof_verify_commits() {
    let (r, _, key_text) = signed_in("login-session");
    r.commit(&[("vibecheck.toml", &check_config("true"))]);
    let (code, text) = r.vc(&[
        "verify",
        "--base",
        "main",
        "--nothing-to-show",
        "config only",
    ]);
    let bundle = committed_bundle(&r);
    let got = bundle.as_ref().and_then(session_of);
    assert!(
        code == 0 && got.as_deref() == Some("s_0123"),
        "CLAIM-FAILED: the committed proof does not carry a verified session (exit {code}, {got:?}):\n{text}"
    );
    assert!(
        !bundle.unwrap().to_string().contains(&key_text),
        "CLAIM-FAILED: the session key is in the proof"
    );
    let tracked = r.out(&["ls-files", ".vibecheck"]);
    let path = tracked
        .lines()
        .find(|f| f.ends_with("attestation.json"))
        .unwrap();
    let (ok, text) = r.vc(&["validate", path]);
    assert!(
        ok == 0,
        "CLAIM-FAILED: validate refused a session-signed proof:\n{text}"
    );
}

#[test]
fn a_check_that_prints_the_session_key_gets_no_committed_proof() {
    let (r, key_file, key_text) = signed_in("login-session-leak");
    let run = format!("cat '{}'", key_file.display());
    r.commit(&[("vibecheck.toml", &check_config(&run))]);
    let (code, text) = r.vc(&[
        "verify",
        "--base",
        "main",
        "--nothing-to-show",
        "config only",
    ]);
    let subject = r.out(&["log", "-1", "--format=%s"]);
    let mut shown = String::new();
    for f in r.out(&["ls-files", ".vibecheck"]).lines() {
        shown.push_str(&String::from_utf8_lossy(&r.show(f)));
    }
    assert!(
        !subject.starts_with("vibecheck:") && !shown.contains(&key_text) && !text.contains(&key_text),
        "CLAIM-FAILED: the session key went into a committed proof (verify exit {code}):\n{subject}\n{text}"
    );
}
