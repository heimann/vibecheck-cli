//! Claim `review-finding-ids-are-unique` (claims.toml). Kept in its own file
//! so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

#[test]
fn the_same_break_on_two_lines_gets_two_ids() {
    let root = std::env::temp_dir().join(format!("vibecheck-ids-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let run = |program: &str, args: &[&str]| {
        Command::new(program)
            .args(args)
            .current_dir(&repo)
            .env("HOME", &root)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("VIBECHECK_SESSION")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
    };
    let write = |p: &str, t: &str| std::fs::write(repo.join(p), t).unwrap();
    run("git", &["init", "-q", "-b", "main", "."]);
    write(".gitignore", ".vibecheck/\n__pycache__/\n");
    write("vibecheck.toml", "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n");
    run("git", &["add", "-A"]);
    run("git", &["commit", "-qm", "base"]);
    run("git", &["checkout", "-qb", "change"]);
    // Three functions end in the same line; the test checks none of them,
    // so the same breaks survive three times, not only twice.
    write(
        "m.py",
        "def a():\n    return 1\n\ndef b():\n    return 1\n\ndef c():\n    return 1\n",
    );
    write("test_m.py", "import unittest\nimport m\n\nclass T(unittest.TestCase):\n    def test_loads(self):\n        self.assertTrue(callable(m.a))\n");
    write("claims.toml", "version = 0\n[[claim]]\nid = \"m\"\nsays = \"a, b and c each return 1.\"\ndepends_on = [\"m.py\"]\n[claim.test]\nrun = \"python3 -m unittest -q test_m\"\nfiles = [\"test_m.py\"]\nfails_with = \"AssertionError\"\n");
    run("git", &["add", "-A"]);
    run("git", &["commit", "-qm", "change"]);
    run(BIN, &["review", "--session", "r", "--out", ".vibecheck/r"]);
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(repo.join(".vibecheck/r/report.json")).unwrap())
            .unwrap();
    let ids: Vec<&str> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "weak-test")
        .map(|f| f["id"].as_str().unwrap())
        .collect();
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        ids.len() >= 6,
        "expected surviving breaks on all three lines, got {ids:?}"
    );
    assert!(
        unique.len() == ids.len(),
        "CLAIM-FAILED: finding ids repeat: {ids:?}"
    );
}
