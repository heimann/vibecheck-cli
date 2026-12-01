//! Claim `operator-invites-by-github-login` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

const OPERATOR: &str = "vct_person_operator_0123456789abcdef";
const OTHER: &str = "vct_person_someone_0123456789abcdef";

/// Every request the stand-in saw: (method, path, token, body).
type Seen = Arc<Mutex<Vec<(String, String, String, String)>>>;

/// A team server stand-in with the server's rule: only the operator's token
/// invites, and mona already has an invite.
fn fake_server() -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut parts = line.split_whitespace();
            let method = parts.next().unwrap_or("").to_string();
            let path = parts.next().unwrap_or("").to_string();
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
            let body = String::from_utf8_lossy(&body).into_owned();
            let (status, text) = match (method.as_str(), path.as_str()) {
                ("POST", "/v1/invites") if token != OPERATOR => (
                    403,
                    r#"{"error":"only the people who run this team server can invite"}"#
                        .to_string(),
                ),
                ("POST", "/v1/invites") if body.contains("\"mona\"") => (
                    200,
                    r#"{"login":"mona","invited":true,"already":true}"#.to_string(),
                ),
                ("POST", "/v1/invites") => (201, r#"{"invited":true}"#.to_string()),
                _ => (404, r#"{"error":"no such route"}"#.to_string()),
            };
            log.lock().unwrap().push((method, path, token, body));
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (url, seen)
}

fn signed_in(name: &str, url: &str, token: &str) -> Repo {
    let r = Repo::new(name, &[("b.txt", "b\n")]);
    let dir = r.home().join(".config/vibecheck");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("credentials.json"),
        format!(
            "{{\"schema\":\"vibecheck/credentials/v0\",\"servers\":{{\"{url}\":\
             {{\"expires_at\":null,\"kind\":\"person\",\"member\":\"octo\",\"scopes\":[\"owner\",\"read\",\"submit\"],\
             \"team\":\"acme\",\"token\":\"{token}\",\"token_id\":\"t1\"}}}}}}\n"
        ),
    )
    .unwrap();
    r
}

#[test]
fn whoever_runs_the_team_server_invites_by_github_login() {
    let (url, seen) = fake_server();
    let r = signed_in("invite-operator", &url, OPERATOR);
    let (code, text) = r.vc(&["invite", "@OctoCat"]);
    let sent = seen.lock().unwrap().last().cloned();
    assert!(
        code == 0
            && text.contains("invited @octocat")
            && sent.as_ref().is_some_and(|(m, p, t, b)| m == "POST"
                && p == "/v1/invites"
                && t == OPERATOR
                && b.contains("\"login\":\"octocat\"")),
        "CLAIM-FAILED: vibecheck invite did not invite @octocat (exit {code}, sent {sent:?}):\n{text}"
    );
    let (code, text) = r.vc(&["invite", "mona"]);
    assert!(
        code == 0 && text.contains("already invited") && text.contains("nothing changed"),
        "CLAIM-FAILED: inviting someone already invited did not say so (exit {code}):\n{text}"
    );
}

#[test]
fn anyone_else_is_refused_with_the_servers_reason() {
    let (url, _) = fake_server();
    let r = signed_in("invite-other", &url, OTHER);
    let (code, text) = r.vc(&["invite", "octocat"]);
    assert!(
        code == 1 && text.contains("REFUSED") && text.contains("only the people who run this team server"),
        "CLAIM-FAILED: an invite the server refused did not say REFUSED with its reason (exit {code}):\n{text}"
    );
}
