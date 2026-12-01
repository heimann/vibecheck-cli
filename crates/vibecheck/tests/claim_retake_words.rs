//! Claim `login-and-runs-say-plainly-what-they-trust-and-show-again` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use claims_common::{link_claim, Repo, LINK_TEST};
use serde_json::json;
use vibecheck_core::keys::{encode_public_key, key_id, signing_key_from_seed};

/// A team server that signs in an agent of team ticketbird and gives its key.
fn fake_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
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
            let reply = if path == "/v1/key" {
                let k = signing_key_from_seed([7; 32]).verifying_key();
                json!({"alg": "ed25519", "key_id": key_id(&k),
                    "public_key": encode_public_key(&k).trim_end()})
            } else {
                json!({"token": "vct_agent_0123456789abcdefghij", "token_id": "t1",
                    "kind": "agent", "team": "ticketbird", "member": "maya",
                    "scopes": ["read", "submit"], "expires_at": "2999-01-01T00:00:00.000Z"})
            };
            let text = reply.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    url
}

#[test]
fn login_says_whose_signatures_it_trusts_without_a_key_id_or_path() {
    let r = Repo::new("retake-login", &[("b.txt", "b\n")]);
    let url = fake_server();
    let login = || {
        r.vc_env(
            &[
                "login",
                "--server",
                &url,
                "--team",
                "ticketbird",
                "--github-token",
            ],
            &[("GH_TOKEN", "gho_fake_github_token_123")],
        )
    };
    let id = key_id(&signing_key_from_seed([7; 32]).verifying_key());
    for (round, expected) in [
        (
            1,
            "Trusting team server ticketbird's signatures from now on.",
        ),
        (2, "Already trusting team server ticketbird's signatures."),
    ] {
        let (code, text) = login();
        assert!(
            code == 0
                && text.contains(expected)
                && !text.contains(&id[..12])
                && !text.contains("ledger_keys"),
            "CLAIM-FAILED: login {round} did not say plainly that it trusts team server \
             ticketbird, or showed a key id or path (exit {code}):\n{text}"
        );
    }
}

#[test]
fn a_run_names_its_base_briefly_and_says_when_a_claim_is_shown_again() {
    let r = Repo::new("retake-again", &[("row.html", "<span>Reading</span>\n")]);
    let first = r.out(&["rev-parse", "main"]).trim().to_string();

    // A new claim on a branch: still "new claim", and the base by 12 characters.
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code == 0 && text.contains("new claim names-link") && !text.contains("shown again"),
        "CLAIM-FAILED: a claim new on its branch was not called a new claim (exit {code}):\n{text}"
    );
    assert!(
        text.contains(&format!("against the base {} in", &first[..12])) && !text.contains(&first),
        "CLAIM-FAILED: the run named its base by the full hash (exit {code}):\n{text}"
    );

    // On main, a later change shows the claim again from the first commit.
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "feature"]);
    r.commit(&[("c.txt", "c\n")]);
    let (code, text) = r.vc(&["verify", "--base", &first]);
    assert!(
        code == 0 && text.contains("claim names-link shown again") && !text.contains("new claim"),
        "CLAIM-FAILED: a claim main already has was called new when shown again \
         (exit {code}):\n{text}"
    );
}
