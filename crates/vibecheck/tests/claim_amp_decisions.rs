#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo};

#[test]
fn amp_exports_supply_visible_text_but_not_forwarded_messages() {
    let r = Repo::new("amp-message", &[("a.txt", "start")]);
    let thread = "T-01a00000-0000-7000-8000-000000000001";
    let bin = r.home().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let amp = bin.join("amp");
    std::fs::write(&amp, r#"#!/bin/sh
[ "$*" = "threads export $AMP_THREAD_ID" ] || exit 1
cat <<'END'
{"id":"T-01a00000-0000-7000-8000-000000000001","messages":[
{"role":"user","messageId":1,"meta":{"fromExecutorThreadID":"other"},"content":[{"type":"text","text":"Forwarded"}]},
{"role":"assistant","messageId":2,"content":[{"type":"text","text":"Invented"}]},
{"role":"user","messageId":3,"content":[{"type":"text","text":"Find  café.\nPlease!"},{"type":"text","hidden":true,"text":"Internal"}]},
{"role":"user","messageId":4,"content":[{"type":"tool_result","text":"Result"}]}]}
END
"#).unwrap();
    r.make_executable(amp.to_str().unwrap());
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let add = |selector: &str| {
        r.vc_env(
            &["decisions", "add", "--amp", selector],
            &[("AMP_THREAD_ID", thread), ("PATH", &path)],
        )
    };
    let (code, out) = add("current");
    assert_eq!(code, 0, "CLAIM-FAILED: {out}");
    for id in [1, 2, 4, 9] {
        assert_ne!(add(&format!("{thread}:{id}")).0, 0);
    }
    assert_eq!(add(&format!("{thread}:3")).0, 0);
    let log = r.vc(&["decisions"]).1;
    assert_eq!(log.matches("Find  café.\\nPlease!").count(), 1);
    assert!(log.contains(thread) && log.contains("message 3"));
    for hidden in ["Internal", "Invented", "Forwarded", "Result"] {
        assert!(!log.contains(hidden));
    }
}

#[test]
fn confirmed_retirement_moves_only_a_dedicated_test_out_of_discovery() {
    let r = Repo::new("discovery", &[("a.txt", "start")]);
    let claim =
        link_claim("node --test tests/name.test.js").replace("tests/link.sh", "tests/name.test.js");
    let test = "// vibecheck: exclusive names-link\nthrow Error('red');\n";
    r.commit(&[("claims.toml", &claim), ("tests/name.test.js", test)]);
    assert_eq!(
        r.vc(&[
            "decisions",
            "add",
            "--account",
            "Link",
            "--claim",
            "names-link"
        ])
        .0,
        0
    );
    let preview = r.vc(&["decisions", "remove", "1"]).1;
    assert!(
        preview.contains("tests/name.test.js.retired"),
        "CLAIM-FAILED: {preview}"
    );
    let token = preview
        .split_once("--confirm ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap();
    let confirm = || r.vc(&["decisions", "remove", "1", "--confirm", token]);
    r.write(&[("tests/name.test.js", "local edits")]);
    assert_ne!(confirm().0, 0);
    assert_eq!(r.read("tests/name.test.js"), "local edits");
    r.write(&[("tests/name.test.js", test)]);
    r.git(&["config", "commit.gpgSign", "true"]);
    r.git(&["config", "gpg.program", "false"]);
    assert_ne!(confirm().0, 0);
    assert!(r.out(&["status", "--porcelain"]).is_empty());
    assert_eq!(r.read("tests/name.test.js"), test);
    assert_eq!(r.read("claims.toml"), claim);
    r.git(&["config", "commit.gpgSign", "false"]);
    let (code, out) = confirm();
    assert_eq!(code, 0, "{out}");
    assert_eq!(r.show("tests/name.test.js.retired"), test.as_bytes());
    assert!(r.out(&["ls-files", "tests/*.test.js"]).is_empty());
    assert!(r.out(&["status", "--porcelain"]).is_empty());
    assert!(r
        .vc(&["decisions", "--all"])
        .1
        .contains("tests/name.test.js.retired"));
}

#[test]
fn another_claim_using_the_same_file_prevents_archiving() {
    let r = Repo::new("discovery-shared", &[("a.txt", "start")]);
    let claim =
        link_claim("node --test tests/name.test.js").replace("tests/link.sh", "tests/name.test.js");
    let other = claim
        .trim_start_matches("version = 0\n")
        .replace("names-link", "shared-link");
    r.commit(&[
        ("claims.toml", &format!("{claim}{other}")),
        ("tests/name.test.js", "// vibecheck: exclusive names-link\n"),
    ]);
    assert_eq!(
        r.vc(&[
            "decisions",
            "add",
            "--account",
            "Link",
            "--claim",
            "names-link"
        ])
        .0,
        0
    );
    let preview = r.vc(&["decisions", "remove", "1"]).1;
    assert!(
        preview.contains("Retire names-link") && !preview.contains(".retired"),
        "{preview}"
    );
}
