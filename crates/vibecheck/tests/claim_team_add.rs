//! Claim `owner-adds-a-teammate` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

const OWNER_TOKEN: &str = "vct_person_owner_0123456789abcdef";
const MEMBER_TOKEN: &str = "vct_person_member_0123456789abcdef";

/// The team's members and every PUT the fake ledger was sent.
#[derive(Default)]
struct Ledger {
    members: BTreeMap<String, String>,
    puts: Vec<String>,
}

type Shared = Arc<Mutex<Ledger>>;

/// A ledger stand-in with the server's rule: rights follow the token
/// holder's current role, and only an owner may change members. octo owns
/// team acme; hubot was an owner and is now a member.
fn fake_ledger() -> (String, Shared) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let state: Shared = Arc::default();
    {
        let mut s = state.lock().unwrap();
        s.members.insert("octo".into(), "owner".into());
        s.members.insert("hubot".into(), "member".into());
    }
    let shared = state.clone();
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
            let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let mut parts = line.split_whitespace();
            let method = parts.next().unwrap_or_default().to_string();
            let path = parts.next().unwrap_or_default().to_string();
            let (status, reply) = answer(&shared, &method, &path, &token, &request);
            let text = reply.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (url, state)
}

fn answer(state: &Shared, method: &str, path: &str, token: &str, req: &Value) -> (u16, Value) {
    let mut s = state.lock().unwrap();
    let who = match token {
        OWNER_TOKEN => "octo",
        MEMBER_TOKEN => "hubot",
        _ => return (401, json!({"error": "a valid bearer token is required"})),
    };
    let owner = s.members.get(who).is_some_and(|r| r == "owner");
    let scopes = if owner {
        json!(["owner", "read", "submit"])
    } else {
        json!(["read", "submit"])
    };
    match (method, path) {
        ("GET", "/v1/me") => (
            200,
            json!({"team": "acme", "token_id": "t1", "kind": "person", "member": who,
                "scopes": scopes, "expires_at": "2999-01-01T00:00:00Z"}),
        ),
        ("GET", "/v1/teams/acme") => (
            200,
            json!({"team": "acme", "members":
            s.members.iter().map(|(l, r)| (l.clone(), json!({"role": r}))).collect::<serde_json::Map<_, _>>()}),
        ),
        ("PUT", p) if p.starts_with("/v1/teams/acme/members/") => {
            s.puts.push(p.to_string());
            if !owner {
                return (
                    403,
                    json!({"error": "this person token lacks the owner scope; it can read, submit"}),
                );
            }
            let login = p.trim_start_matches("/v1/teams/acme/members/").to_string();
            let role = req["role"].as_str().unwrap_or("member").to_string();
            s.members.insert(login, role);
            (204, json!({}))
        }
        _ => (404, json!({"error": "no such route"})),
    }
}

fn signed_in_as(r: &Repo, url: &str, token: &str, member: &str) {
    let dir = r.home().join(".config/vibecheck");
    std::fs::create_dir_all(&dir).unwrap();
    let doc = json!({"schema": "vibecheck/credentials/v0", "servers": {url: {
        "expires_at": "2999-01-01T00:00:00Z", "kind": "person", "member": member,
        "scopes": ["owner", "read", "submit"], "team": "acme", "token": token, "token_id": "t1"}}});
    std::fs::write(dir.join("credentials.json"), doc.to_string()).unwrap();
}

#[test]
fn an_owner_adds_a_teammate_and_anyone_else_is_refused() {
    let r = Repo::new("team-add", &[("b.txt", "b\n")]);
    let (url, state) = fake_ledger();

    // The owner adds someone new.
    signed_in_as(&r, &url, OWNER_TOKEN, "octo");
    let (code, text) = r.vc(&["team", "add", "@Stranger"]);
    let role = state.lock().unwrap().members.get("stranger").cloned();
    assert!(
        code == 0
            && role.as_deref() == Some("member")
            && text.contains("added @stranger to team acme"),
        "CLAIM-FAILED: the team's owner could not add a teammate (exit {code}, role {role:?}):\n{text}"
    );

    // Someone already in the team is left as they are: no request that could
    // change an owner into a member.
    let before = state.lock().unwrap().puts.len();
    let (code, text) = r.vc(&["team", "add", "octo"]);
    let s = state.lock().unwrap();
    let (role, sent) = (s.members.get("octo").cloned(), s.puts.len() - before);
    drop(s);
    assert!(
        code == 0 && role.as_deref() == Some("owner") && sent == 0 && text.contains("already"),
        "CLAIM-FAILED: adding an existing owner changed them or sent a change \
         (exit {code}, role {role:?}, {sent} PUTs):\n{text}"
    );

    // A member, here a demoted owner whose saved login still lists owner, is refused.
    signed_in_as(&r, &url, MEMBER_TOKEN, "hubot");
    let (code, text) = r.vc(&["team", "add", "carol"]);
    let carol = state.lock().unwrap().members.get("carol").cloned();
    assert!(
        code != 0 && carol.is_none() && text.contains("REFUSED") && !text.contains("added @"),
        "CLAIM-FAILED: someone who is not the team's owner was not plainly refused \
         (exit {code}, carol {carol:?}):\n{text}"
    );
}
