//! Claim `browser-login-waits-through-several-polls` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

const PERSON_TOKEN: &str = "vct_person_0123456789abcdefghij";

/// A ledger stand-in whose browser login stays pending for two polls, as it
/// does while the person is still signing in, then answers with a token.
fn fake_server() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let polls = Arc::new(AtomicUsize::new(0));
    let seen = polls.clone();
    let page = url.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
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
            let info = r#""token_id":"t1","kind":"person","team":"acme","member":"octo","scopes":["owner","read","submit"],"expires_at":"2026-12-29T00:00:00.000Z""#;
            let (status, text) = match path.as_str() {
                "/v1/login/device" => (
                    201,
                    format!(
                        r#"{{"device_code":"dc_0123456789abcdef","user_code":"ABCD-EFGH","expires_in":600,"interval":1,"verification_uri_complete":"{page}/login/device?code=ABCD-EFGH"}}"#
                    ),
                ),
                "/v1/login/device/token" if seen.fetch_add(1, Ordering::SeqCst) < 2 => {
                    (202, r#"{"status":"pending"}"#.to_string())
                }
                "/v1/login/device/token" => {
                    (201, format!(r#"{{"token":"{PERSON_TOKEN}",{info}}}"#))
                }
                "/v1/me" => (200, format!("{{{info}}}")),
                _ => (404, r#"{"error":"no such route"}"#.to_string()),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (url, polls)
}

#[test]
fn a_browser_login_still_pending_after_one_poll_signs_in() {
    let r = Repo::new("login-browser", &[("b.txt", "b\n")]);
    let (url, polls) = fake_server();
    let (code, text) = r.vc(&["login", "--server", &url, "--team", "acme"]);
    let saved = std::fs::read_to_string(r.home().join(".config/vibecheck/credentials.json"))
        .unwrap_or_default();
    assert!(
        code == 0 && saved.contains(PERSON_TOKEN),
        "CLAIM-FAILED: a browser login that was pending for two polls did not sign in \
         (exit {code}, {} polls):\n{text}",
        polls.load(Ordering::SeqCst)
    );
    assert!(
        polls.load(Ordering::SeqCst) == 3,
        "CLAIM-FAILED: login polled {} times, not until the ledger answered",
        polls.load(Ordering::SeqCst)
    );
}
