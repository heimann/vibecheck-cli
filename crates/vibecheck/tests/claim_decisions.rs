#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo};

#[test]
fn local_decisions_keep_their_source_and_retire_independently() {
    let r = Repo::new(
        "decisions",
        &[
            ("claims.toml", &link_claim("sh tests/link.sh")),
            ("AGENTS.md", "Existing rules\n"),
        ],
    );
    let install = r.vc(&["decisions", "install"]);
    assert_eq!(install.0, 0, "CLAIM-FAILED: {}", install.1);
    let rules = r.read("AGENTS.md");
    assert!(rules.starts_with("Existing rules\n") && rules.contains("decisions add"));
    assert_eq!(r.vc(&["decisions", "install"]).0, 0);
    assert_eq!(rules, r.read("AGENTS.md"));
    let add = [
        "decisions",
        "add",
        "--account",
        "Link names",
        "--assumed",
        "Open here",
        "--claim",
        "names-link",
    ];
    assert_ne!(
        r.vc(&["decisions", "add", "--account", "X", "--claim", "missing"])
            .0,
        0
    );
    assert_eq!(r.vc(&add).0, 0);
    assert_eq!(r.vc(&add).0, 0);
    let list = || r.vc(&["decisions"]).1;
    let before = list();
    assert_eq!(before.matches("Agent’s account").count(), 1);
    assert!(
        before.contains("Assumption")
            && before.contains(r.out(&["rev-parse", "--short=12", "HEAD"]).trim())
    );
    let preview = r.vc(&["decisions", "remove", "2"]).1;
    assert!(preview.contains("tests/link.sh") && preview.contains("Link names"));
    assert_eq!(list(), before);
    let token = preview
        .split_once("--confirm ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap();
    let confirm = ["decisions", "remove", "2", "--confirm", token];
    assert_ne!(r.vc(&["decisions", "remove", "1", "--confirm", token]).0, 0);
    assert_eq!(r.vc(&confirm).0, 0);
    assert!(list().contains("Link names") && !list().contains("Open here"));
    assert!(r.vc(&["decisions", "--all"]).1.contains("removed"));
    assert_eq!(r.out(&["status", "--porcelain"]).trim(), "M AGENTS.md");
}

#[test]
fn snapshots_only_the_requested_issue_and_refuses_bot_attribution() {
    let r = Repo::new("decision-source", &[("b.txt", "b")]);
    r.git(&[
        "remote",
        "add",
        "origin",
        "git@github.com:owner/project.git",
    ]);
    let bin = r.home().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let gh = bin.join("gh");
    std::fs::write(&gh, r#"#!/bin/sh
echo "{\"html_url\":\"https://github.com/owner/project/issues/7\",\"user\":{\"login\":\"author\",\"type\":\"$KIND\"},\"title\":\"Save notes\",\"body\":\"Keep  this spacing.\"}"
"#).unwrap();
    r.make_executable(gh.to_str().unwrap());
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let add = |n, kind| {
        r.vc_env(
            &["decisions", "add", "--issue", n],
            &[("PATH", &path), ("KIND", kind)],
        )
    };
    assert_ne!(add("7", "Bot").0, 0);
    assert_ne!(add("8", "User").0, 0);
    assert!(r.vc(&["decisions"]).1.contains("No active decisions"));
    assert_eq!(add("7", "User").0, 0);
    std::fs::remove_file(gh).unwrap();
    let log = r.vc(&["decisions", "--all"]).1;
    assert!(
        log.contains("@author")
            && log.contains("Save notes")
            && log.contains("Keep  this spacing.")
    );
}
