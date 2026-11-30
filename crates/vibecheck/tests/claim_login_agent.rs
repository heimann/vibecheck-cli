//! Claim `agent-login-saves-a-one-team-token` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// One request the fake server saw: method, path, authorization header, body.
type Seen = Arc<Mutex<Vec<(String, String, String, String)>>>;

/// A ledger stand-in on localhost. `answer` maps (method, path) to a status
/// and a JSON body.
fn fake_server(answer: fn(&str, &str) -> (u16, String)) -> (String, Seen) {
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
            let (mut length, mut auth) = (0usize, String::new());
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
                if lower.starts_with("authorization:") {
                    auth = h["authorization:".len()..].trim().to_string();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            log.lock().unwrap().push((
                method.clone(),
                path.clone(),
                auth,
                String::from_utf8_lossy(&body).into_owned(),
            ));
            let (status, text) = answer(&method, &path);
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (url, seen)
}

const AGENT_TOKEN: &str = "vct_agent_0123456789abcdefghij";

fn agent_answer(method: &str, path: &str) -> (u16, String) {
    let info = r#""token_id":"t1","kind":"agent","team":"acme","member":"octo","scopes":["read","submit"],"expires_at":"2026-12-06T00:00:00.000Z""#;
    match (method, path) {
        ("POST", "/v1/login/github") => (201, format!(r#"{{"token":"{AGENT_TOKEN}",{info}}}"#)),
        ("GET", "/v1/me") => (200, format!("{{{info}}}")),
        _ => (404, r#"{"error":"no such route"}"#.into()),
    }
}

/// A server that wrongly hands an agent login owner rights.
fn owner_answer(_: &str, _: &str) -> (u16, String) {
    (
        201,
        r#"{"token":"vct_owner_0123456789abcdefghij","token_id":"t2","kind":"agent","team":"acme","member":"octo","scopes":["owner","read","submit"],"expires_at":null}"#
            .into(),
    )
}

#[test]
fn an_agent_signs_in_with_github_and_gets_a_saved_one_team_token() {
    let r = Repo::new("login-agent", &[("b.txt", "b\n")]);
    let (url, seen) = fake_server(agent_answer);
    let env = [("GH_TOKEN", "gho_fake_github_token_123")];
    let (code, text) = r.vc_env(
        &[
            "login",
            "--server",
            &url,
            "--team",
            "acme",
            "--github-token",
        ],
        &env,
    );
    assert!(
        code == 0,
        "CLAIM-FAILED: vibecheck login --github-token did not sign in (exit {code}):\n{text}"
    );
    let file = r.home().join(".config/vibecheck/credentials.json");
    let saved = std::fs::read_to_string(&file).unwrap_or_default();
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file)
            .map(|m| m.permissions().mode() & 0o777)
            .ok();
        assert!(
            mode == Some(0o600) && saved.contains(AGENT_TOKEN) && saved.contains(&url),
            "CLAIM-FAILED: the agent token was not saved privately for {url} ({mode:?}):\n{saved}"
        );
    }
    let first = seen.lock().unwrap()[0].clone();
    assert!(
        first.1 == "/v1/login/github"
            && first.3.contains("gho_fake_github_token_123")
            && first.3.contains("\"team\":\"acme\""),
        "CLAIM-FAILED: login did not send the GitHub token and team: {first:?}"
    );
    // Later calls use the saved token, with no flag or variable.
    let (code, text) = r.vc(&["whoami"]);
    let last = seen.lock().unwrap().last().cloned().unwrap();
    assert!(
        code == 0 && last.2 == format!("Bearer {AGENT_TOKEN}") && text.contains("team acme"),
        "CLAIM-FAILED: whoami did not use the saved login (exit {code}, sent {last:?}):\n{text}"
    );
    // An agent login must name its one team.
    let (code, text) = r.vc_env(&["login", "--server", &url, "--github-token"], &env);
    assert!(
        code == 2 && text.contains("--team"),
        "CLAIM-FAILED: an agent login without --team was not refused (exit {code}):\n{text}"
    );
}

#[test]
fn an_agent_login_never_keeps_owner_rights() {
    let r = Repo::new("login-owner", &[("b.txt", "b\n")]);
    let (url, _) = fake_server(owner_answer);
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
    let file = r.home().join(".config/vibecheck/credentials.json");
    let saved = std::fs::read_to_string(&file).unwrap_or_default();
    assert!(
        code == 1 && text.contains("REFUSED") && !saved.contains("vct_owner"),
        "CLAIM-FAILED: an agent login kept a token with owner rights (exit {code}):\n{text}\n{saved}"
    );
}
