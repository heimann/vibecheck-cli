//! Claim `login-and-views-read-plainly` (claims.toml).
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

fn person(method: &str, path: &str) -> (u16, String) {
    let info = r#""token_id":"tok_ba0f30801a2fdebf","kind":"agent","team":"acme","member":"maya","scopes":["read","submit"],"expires_at":"2026-12-30T14:45:00.673Z""#;
    match (method, path) {
        ("POST", "/v1/login/github") => (
            201,
            format!(r#"{{"token":"vct_person_0123456789abcdefgh",{info}}}"#),
        ),
        ("GET", "/v1/me") => (200, format!("{{{info}}}")),
        _ => (404, r#"{"error":"no such route"}"#.into()),
    }
}

#[test]
fn signing_in_names_the_person_and_team_without_token_ids() {
    let r = Repo::new("plain-login", &[("b.txt", "b\n")]);
    let (url, _) = fake_server(person);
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
    let (_, who) = r.vc(&["whoami"]);
    for t in [&text, &who] {
        assert!(
            t.contains("an agent for @maya on team acme until 2026-12-30")
                && !t.contains("tok_ba0f")
                && !t.contains("can read")
                && !t.contains("14:45:00"),
            "CLAIM-FAILED: signing in (exit {code}) printed:\n{t}"
        );
    }
}

#[test]
fn history_covers_and_runs_leave_out_what_says_nothing() {
    let r = Repo::new("plain-views", &[("a.txt", "x\n")]);
    let (code, covers) = r.vc(&["covers", "a.txt"]);
    assert!(
        code == 0 && covers.starts_with("No claims yet."),
        "CLAIM-FAILED: covers with no claims (exit {code}) printed:\n{covers}"
    );
    r.commit(&[("docs.md", "how to run\n")]);
    let (code, run) = r.vc(&["--nothing-to-show", "docs only"]);
    let rows: Vec<usize> = run
        .lines()
        .filter(|l| l.contains("required"))
        .map(|l| l.find("required").unwrap_or(0))
        .collect();
    assert!(
        code == 0
            && !run.contains("that this machine matches CI")
            && run.contains("vibecheck explain")
            && rows.windows(2).all(|w| w[0] == w[1]),
        "CLAIM-FAILED: the run (exit {code}) printed:\n{run}"
    );
    let (_, explain) = r.vc(&["explain", "HEAD"]);
    assert!(
        explain.contains("that this machine matches CI"),
        "CLAIM-FAILED: explain no longer says what no run proves:\n{explain}"
    );
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "feature"]);
    let (_, history) = r.vc(&["history"]);
    assert!(
        !history.contains(" init\n") && history.contains("PASSED"),
        "CLAIM-FAILED: history listed a commit from before vibecheck was set up:\n{history}"
    );
}
