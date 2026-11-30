//! Claim `review-counts-a-catch-that-keeps-its-failure` (claims.toml). Kept
//! in its own file so vibecheck can copy it onto the old code and see it
//! fail there.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

fn run(root: &Path, program: &str, args: &[&str]) -> String {
    let out = Command::new(program)
        .args(args)
        .current_dir(root.join("repo"))
        .env("HOME", root)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env_remove("VIBECHECK_SESSION")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

const CLAIMS: &str = r#"version = 0
[[claim]]
id = "big"
says = "Orders of 100 or more get 10 off."
depends_on = ["price.py"]
[claim.test]
run = "sh t.sh"
files = ["t.sh", "test_big.py"]
fails_with = "FAILED"
"#;

const TEST: &str = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(100), 90)\n        self.assertEqual(discount(50), 50)\n";

/// A repo whose claim test, on a failure, runs `on_fail` before exiting 1.
fn setup(name: &str, on_fail: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("vibecheck-kept-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let write = |p: &str, t: &str| std::fs::write(root.join("repo").join(p), t).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main", "."]);
    write(".gitignore", ".vibecheck/\n__pycache__/\n");
    write("price.py", "def discount(total):\n    return total\n");
    write("notes.txt", "n\n");
    write("cases.sim-regressions.jsonl", "{\"seed\":1}\n");
    write("vibecheck.toml", "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n");
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "base"]);
    run(&root, "git", &["checkout", "-qb", "change"]);
    write(
        "price.py",
        "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n",
    );
    write("test_big.py", TEST);
    write(
        "t.sh",
        &format!("python3 -m unittest -q test_big && exit 0\n{on_fail}\nexit 1\n"),
    );
    write("claims.toml", CLAIMS);
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "change"]);
    root
}

/// The result of every break the review tried, and the review's output.
fn results(name: &str, on_fail: &str) -> (Vec<String>, String) {
    let root = setup(name, on_fail);
    let out = run(
        &root,
        BIN,
        &[
            "review",
            "--session",
            "r",
            "--base",
            "main",
            "--max-mutants",
            "40",
            "--out",
            ".vibecheck/r",
        ],
    );
    let record = std::fs::read(root.join("repo/.vibecheck/r/evidence/big/record.json"))
        .ok()
        .map(|b| serde_json::from_slice::<Value>(&b).unwrap());
    let _ = std::fs::remove_dir_all(&root);
    let list = record
        .as_ref()
        .and_then(|r| r["body"]["mutants"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .map(|m| m["result"].as_str().unwrap_or("").to_string())
        .collect();
    (list, out)
}

#[test]
fn a_test_that_appends_its_failing_case_still_catches_the_break() {
    let (kept, out) = results(
        "append",
        "echo '{\"seed\":2}' >> cases.sim-regressions.jsonl",
    );
    assert!(
        kept.iter().any(|r| r == "killed") && !kept.iter().any(|r| r == "unclear"),
        "CLAIM-FAILED: breaks the test caught, then kept their failing case, read {kept:?}: {out}"
    );
    // Anything else a test changes still makes the break unclear.
    for (name, on_fail) in [
        (
            "rewrite",
            "echo '{\"seed\":2}' > cases.sim-regressions.jsonl",
        ),
        ("other", "echo x >> notes.txt"),
    ] {
        let (got, out) = results(name, on_fail);
        assert!(
            got.iter().any(|r| r == "unclear") && !got.iter().any(|r| r == "killed"),
            "CLAIM-FAILED: a test that ran `{on_fail}` on failure gave {got:?}: {out}"
        );
    }
}
