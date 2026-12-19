#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo};

fn confirm(r: &Repo, id: &str, preview: &str) -> (i32, String) {
    let token = preview
        .split_once("--confirm ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap();
    r.vc(&["decisions", "remove", id, "--confirm", token])
}

#[test]
fn retires_only_exclusive_checks_and_keeps_audit_trail() {
    let r = Repo::new("exclusive", &[("a.txt", "start")]);
    let claim = link_claim("sh tests/link.sh") + "already_true = true\n";
    let second = claim
        .trim_start_matches("version = 0\n")
        .replace("names-link", "open-here")
        .replace("link.sh", "here.sh");
    let both = format!("{claim}\n{second}");
    r.commit(&[
        ("claims.toml", &both),
        ("tests/link.sh", "exit 0"),
        ("tests/here.sh", "exit 1"),
    ]);
    assert_eq!(
        r.vc(&[
            "decisions",
            "add",
            "--account",
            "Links",
            "--claim",
            "names-link",
            "--assumed",
            "Same tab",
            "--claim",
            "names-link",
            "--claim",
            "open-here"
        ])
        .0,
        0
    );
    let verify = ["verify", "--nothing-to-show", "check existing behavior"];
    let (code, before) = r.vc(&verify);
    assert!(code != 0 && before.contains("open-here"), "{before}");
    let preview = r.vc(&["decisions", "remove", "2"]).1;
    assert!(
        preview.contains("Retire open-here") && preview.contains("Keep names-link"),
        "CLAIM-FAILED: {preview}"
    );
    assert_eq!(r.read("claims.toml"), both);
    r.write(&[("claims.toml", "# my edits\n")]);
    assert_ne!(confirm(&r, "2", &preview).0, 0);
    assert_eq!(r.read("claims.toml"), "# my edits\n");
    r.write(&[("claims.toml", &both)]);
    let result = confirm(&r, "2", &preview);
    assert_eq!(result.0, 0, "{}", result.1);
    assert_eq!(r.read("claims.toml"), claim);
    assert_eq!(r.out(&["show", "HEAD:claims.toml"]).trim(), claim.trim());
    assert_eq!(r.out(&["show", "HEAD^:claims.toml"]), both);
    assert!(r
        .vc(&["decisions", "--all"])
        .1
        .contains("Retired: open-here"));
    assert!(!r.vc(&["decisions"]).1.contains("Same tab"));
    assert_eq!(r.read("tests/here.sh"), "exit 1");
    let (code, after) = r.vc(&verify);
    assert!(code == 0 && after.contains("names-link"), "{after}");
}

#[test]
fn existing_changed_and_required_claims_survive_and_stale_previews_fail() {
    let old = link_claim("sh tests/link.sh");
    let r = Repo::new("preserve-claims", &[("claims.toml", &old)]);
    let claim = |id: &str| {
        old.trim_start_matches("version = 0\n")
            .replace("names-link", id)
            .replace("link.sh", &format!("{id}.sh"))
    };
    let both = format!("{old}{}{}", claim("order"), claim("display"));
    r.commit(&[("claims.toml", &both), ("tests/display.sh", "exit 0")]);
    let add = r.vc(&[
        "decisions",
        "add",
        "--account",
        "Display",
        "--claim",
        "names-link",
        "--claim",
        "display",
        "--claim",
        "order",
    ]);
    assert_eq!(add.0, 0, "{}", add.1);
    let preview = || r.vc(&["decisions", "remove", "1"]).1;
    let before = preview();
    assert!(
        before.contains("Keep names-link")
            && before.contains("Retire order")
            && before.contains("Retire display"),
        "{before}"
    );
    let dependent = claim("grid").replace("[claim.test]", "needs = [\"order\"]\n[claim.test]");
    r.commit(&[
        ("claims.toml", &format!("{both}{dependent}")),
        ("tests/display.sh", "echo new"),
    ]);
    assert_ne!(confirm(&r, "1", &before).0, 0);
    let after = preview();
    assert!(
        after.contains("Keep order")
            && after.contains("Keep display")
            && after.contains("Keep grid")
            && after.contains("No checks will stop"),
        "{after}"
    );
    let head = r.out(&["rev-parse", "HEAD"]);
    assert_eq!(confirm(&r, "1", &after).0, 0);
    assert_eq!(head, r.out(&["rev-parse", "HEAD"]));
}

#[test]
fn reads_only_user_events_from_the_matching_local_codex_session() {
    let r = Repo::new("local-chat", &[("a.txt", "start")]);
    let id = "019abcde-0000-4000-8000-000000000000";
    let dir = r.home().join(".codex/sessions/2026/12/18");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("rollout-2026-12-18T12-00-00-{id}.jsonl"));
    let root = r.out(&["rev-parse", "--show-toplevel"]);
    let events = r#"{"type":"session_meta","payload":{"id":"SESSION","cwd":"ROOT"}}
{"type":"event_msg","payload":{"type":"user_message","message":"Earlier"}}
{"type":"event_msg","payload":{"type":"agent_message","message":"Never quote this"}}
{"type":"event_msg","payload":{"type":"user_message","message":"Keep  spacing.\nYes!"}}
"#
    .replace("SESSION", id);
    let source = format!("2026-12-18/{id}:2");
    let add = || {
        r.vc_env(
            &[
                "decisions",
                "add",
                "--codex",
                &source,
                "--assumed",
                "Same tab",
            ],
            &[("CODEX_HOME", r.home().join(".codex").to_str().unwrap())],
        )
    };
    std::fs::write(&file, events.replace("ROOT", "/elsewhere")).unwrap();
    assert_ne!(add().0, 0);
    std::fs::write(&file, events.replace("ROOT", root.trim())).unwrap();
    let (code, out) = add();
    assert_eq!(code, 0, "CLAIM-FAILED: {out}");
    std::fs::remove_file(file).unwrap();
    let log = r.vc(&["decisions"]).1;
    assert!(
        log.contains("Codex")
            && log.contains("Keep  spacing.\\nYes!")
            && log.contains("Assumption for #1")
    );
    assert!(!log.contains("Earlier") && !log.contains("Never quote this"));
}
