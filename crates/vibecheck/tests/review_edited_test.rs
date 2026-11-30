//! Claim `review-never-reviews-an-edited-test` (claims.toml). Kept in its
//! own file so vibecheck can copy it onto the old code and see it fail there.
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
says = "Orders of 100 or more get 10 off, and a negative total is refused."
depends_on = ["price.py"]
[claim.test]
run = "python3 -m unittest -q test_big"
files = ["test_big.py"]
fails_with = "AssertionError"
"#;

const BASE_CODE: &str = "def discount(total):\n    if total < 0:\n        raise ValueError(total)\n    if total >= 100:\n        return total - 10\n    return total\n";
const BASE_TEST: &str = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(50), 50)\n        with self.assertRaises(ValueError):\n            discount(-1)\n";

fn write(root: &Path, p: &str, t: &str) {
    std::fs::write(root.join("repo").join(p), t).unwrap();
}

/// A base with the claim, its guard and its full test, and a change that
/// rewrites the discount line and replaces the test with `test`, and the
/// code with `code`.
fn setup(name: &str, code: &str, test: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("vibecheck-edited-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main", "."]);
    write(&root, ".gitignore", ".vibecheck/\n__pycache__/\n");
    write(&root, "price.py", BASE_CODE);
    write(&root, "test_big.py", BASE_TEST);
    write(&root, "claims.toml", CLAIMS);
    write(&root, "vibecheck.toml", "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n");
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "base"]);
    run(&root, "git", &["checkout", "-qb", "change"]);
    write(&root, "price.py", code);
    write(&root, "test_big.py", test);
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "change"]);
    // The author's run, so the review is by another session.
    run(
        &root,
        BIN,
        &["verify", "--base", "main", "--session", "author"],
    );
    root
}

struct Review {
    out: String,
    record: Option<Value>,
    findings: Vec<Value>,
}

fn review(name: &str, code: &str, test: &str) -> Review {
    let root = setup(name, code, test);
    let out = run(
        &root,
        BIN,
        &[
            "review",
            "--session",
            "reviewer",
            "--base",
            "main",
            "--max-mutants",
            "40",
            "--out",
            ".vibecheck/r",
        ],
    );
    let dir = root.join("repo/.vibecheck/r");
    let read = |p: PathBuf| {
        std::fs::read(p)
            .ok()
            .map(|b| serde_json::from_slice::<Value>(&b).unwrap())
    };
    let record = read(dir.join("evidence/big/record.json"));
    let findings = read(dir.join("report.json"))
        .and_then(|r| r["findings"].as_array().cloned())
        .unwrap_or_default();
    let _ = std::fs::remove_dir_all(&root);
    Review {
        out,
        record,
        findings,
    }
}

fn has(findings: &[Value], kind: &str) -> bool {
    findings
        .iter()
        .any(|f| f["kind"] == kind && f["status"] == "open")
}

#[test]
fn an_edited_test_never_reads_holds_reviewed() {
    // Drops the guard and weakens the test; the sentence is kept.
    let weakened_code = "def discount(total):\n    if total >= 100:\n        return total - 10  # faster\n    return total\n";
    let weakened_test = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(50), 50)\n";
    let weak = review("weak", weakened_code, weakened_test);
    let holds = |r: &Review| {
        r.out.contains("holds, reviewed")
            || r.record.as_ref().is_some_and(|v| v["outcome"] == "holds")
    };
    assert!(
        !holds(&weak),
        "CLAIM-FAILED: a change that dropped a guard and weakened the test reads holds: {}",
        weak.out
    );
    assert!(
        weak.record.is_none() && has(&weak.findings, "base-test-fails"),
        "CLAIM-FAILED: the base's test was not run against the change, or its failure not reported: {}",
        weak.out
    );
    assert!(
        weak.findings.iter().any(|f| f["kind"] == "unprobed-change"
            && f["says"].as_str().unwrap_or("").contains("removed")),
        "CLAIM-FAILED: the review did not say the removed lines were not tried: {}",
        weak.out
    );
    // A test edited to check more, with the guard kept: the base's test
    // passes, and still nothing reads reviewed from the edited test.
    let kept_code = "def discount(total):\n    if total < 0:\n        raise ValueError(total)\n    if total >= 100:\n        return total - 10  # faster\n    return total\n";
    let stronger = format!("{BASE_TEST}        self.assertEqual(discount(100), 90)\n");
    let more = review("more", kept_code, &stronger);
    assert!(
        !holds(&more)
            && has(&more.findings, "edited-test")
            && !has(&more.findings, "base-test-fails"),
        "CLAIM-FAILED: a strengthened test on kept code read {}",
        more.out
    );
}
