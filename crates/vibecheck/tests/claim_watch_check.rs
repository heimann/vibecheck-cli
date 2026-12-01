//! Claim `watch-check-runs-live-use-and-outside-checks-plainly` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

const TOKEN: &str = "vct_person_reader_0123456789abcdef";
const SHA: &str = "ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12ab12";

/// How the fake team server answers: "good", "broken" or "empty".
type Mode = Arc<Mutex<&'static str>>;
/// The (method, path) of every request it was sent.
type Sent = Arc<Mutex<Vec<(String, String)>>>;

fn reply(mode: &str, method: &str, path: &str) -> (u16, Value) {
    let path = path.split('?').next().unwrap_or_default();
    match (method, path) {
        ("GET", "/v1/watches") => (
            200,
            json!({"watches": [{"id": "w0123456789ab", "app": "keepsake", "url": "https://keepsake.example/api/evidence",
                "pinned_key": {"environment": "production"}, "active": true}]}),
        ),
        ("POST", "/v1/watches/w0123456789ab/check") => {
            (200, json!({"index": 7, "entry": {"document_sha256": SHA}}))
        }
        ("GET", p) if p == format!("/v1/records/{SHA}") => {
            let (outcome, standing, failed) = if mode == "broken" {
                ("contradicted", "contradicted", 1)
            } else {
                ("no_contradiction", "holding", 0)
            };
            let claims = if mode == "empty" {
                json!([])
            } else {
                json!([{"id": "collection-names-link", "standing": standing, "decided_by": "runtime",
                    "seen": {"checked": 24, "failed": failed, "needed": 20}}])
            };
            (
                200,
                json!({"schema": "vibecheck/runtime-check/v0", "outcome": outcome, "reason": null, "claims": claims}),
            )
        }
        ("POST", "/v1/watches/w0123456789ab/probes/run") => {
            let outcome = if mode == "broken" { "broken" } else { "holds" };
            (
                200,
                json!({"results": [{"claim": "signin-page-loads", "outcome": outcome, "index": 8,
                    "document_sha256": SHA}]}),
            )
        }
        _ => (404, json!({"error": "not found"})),
    }
}

fn fake_server() -> (String, Mode, Sent) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mode: Mode = Arc::new(Mutex::new("good"));
    let sent: Sent = Arc::default();
    let (m, s) = (mode.clone(), sent.clone());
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
            let mut parts = line.split_whitespace();
            let method = parts.next().unwrap_or_default().to_string();
            let path = parts.next().unwrap_or_default().to_string();
            s.lock().unwrap().push((method.clone(), path.clone()));
            let (status, answer) = if token == TOKEN {
                reply(*m.lock().unwrap(), &method, &path)
            } else {
                (401, json!({"error": "unknown token"}))
            };
            let text = answer.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (url, mode, sent)
}

fn signed_in(r: &Repo, url: &str) {
    let dir = r.home().join(".config/vibecheck");
    std::fs::create_dir_all(&dir).unwrap();
    let doc = json!({"schema": "vibecheck/credentials/v0", "servers": {url: {
        "expires_at": "2999-01-01T00:00:00Z", "kind": "person", "member": "octo",
        "scopes": ["read", "submit"], "team": "acme", "token": TOKEN, "token_id": "t1"}}});
    std::fs::write(dir.join("credentials.json"), doc.to_string()).unwrap();
}

#[test]
fn watch_check_says_plainly_what_live_use_and_outside_checks_found() {
    let r = Repo::new("watch-check", &[("b.txt", "b\n")]);
    let (url, mode, sent) = fake_server();
    signed_in(&r, &url);

    let (code, text) = r.vc(&["watch", "check"]);
    let paths = sent.lock().unwrap().clone();
    let ran = |m: &str, p: &str| paths.iter().any(|(a, b)| a == m && b.starts_with(p));
    assert!(
        code == 0
            && ran("POST", "/v1/watches/w0123456789ab/check")
            && ran("POST", "/v1/watches/w0123456789ab/probes/run")
            && text.contains("Live use of keepsake (production)")
            && text.contains(
                "collection-names-link holds in live use: 24 checks, none failed (20 needed)"
            )
            && text.contains("signin-page-loads holds"),
        "CLAIM-FAILED: watch check did not run both checks and say plainly that they hold \
         (exit {code}): {paths:?}\n{text}"
    );

    *mode.lock().unwrap() = "broken";
    let (code, text) = r.vc(&["watch", "check", "keepsake"]);
    assert!(
        code != 0
            && text.contains("collection-names-link is BROKEN in live use: 24 checks, 1 failed")
            && text.contains("signin-page-loads is BROKEN"),
        "CLAIM-FAILED: a broken claim was not reported as broken, non-zero (exit {code}):\n{text}"
    );

    // A check that covered no claims is not a pass.
    *mode.lock().unwrap() = "empty";
    let (code, text) = r.vc(&["watch", "check"]);
    assert!(
        code != 0 && text.contains("no claims were checked"),
        "CLAIM-FAILED: a live-use check of no claims passed (exit {code}):\n{text}"
    );

    // An app the team server does not watch: nothing is checked.
    let before = sent.lock().unwrap().len();
    let (code, text) = r.vc(&["watch", "check", "ticketbooth"]);
    let checks = sent.lock().unwrap()[before..]
        .iter()
        .filter(|(m, _)| m == "POST")
        .count();
    assert!(
        code != 0 && checks == 0 && text.contains("ticketbooth"),
        "CLAIM-FAILED: watch check of an unwatched app ran something (exit {code}):\n{text}"
    );
}
