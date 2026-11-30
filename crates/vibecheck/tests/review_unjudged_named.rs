//! Claim `review-names-each-unjudged-break` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::Path;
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

#[test]
fn each_unjudged_break_is_named_with_where_and_why() {
    let root = std::env::temp_dir().join(format!("vibecheck-unjudged-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let write = |p: &str, t: &str| std::fs::write(root.join("repo").join(p), t).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main", "."]);
    write(".gitignore", ".vibecheck/\n__pycache__/\n");
    write("price.py", "def discount(total):\n    return total\n");
    write("notes.txt", "n\n");
    write("vibecheck.toml", "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n");
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "base"]);
    run(&root, "git", &["checkout", "-qb", "change"]);
    write(
        "price.py",
        "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n",
    );
    write("test_big.py", TEST);
    // On a failure the test also changes a tracked file, so no break it
    // fails on can be judged.
    write(
        "t.sh",
        "python3 -m unittest -q test_big && exit 0\necho x >> notes.txt\nexit 1\n",
    );
    write("claims.toml", CLAIMS);
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "change"]);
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
    let report = std::fs::read(root.join("repo/.vibecheck/r/report.json"))
        .ok()
        .map(|b| serde_json::from_slice::<Value>(&b).unwrap());
    let _ = std::fs::remove_dir_all(&root);
    let findings = report
        .and_then(|r| r["findings"].as_array().cloned())
        .unwrap_or_default();
    let Some(f) = findings.iter().find(|f| f["kind"] == "unjudged") else {
        panic!("CLAIM-FAILED: no unjudged finding: {out}");
    };
    let says = f["says"].as_str().unwrap_or("");
    let named = says.matches("price.py:").count();
    let count: usize = says
        .split_whitespace()
        .next()
        .and_then(|n| n.parse().ok())
        .unwrap_or(0);
    assert!(
        count > 0 && named == count && says.contains("changed tracked files"),
        "CLAIM-FAILED: the unjudged finding does not name each break with its file, line and why: {says}"
    );
}
