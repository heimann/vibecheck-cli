//! Claim `review-and-gate-name-the-change-and-its-blocking-note` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

fn run(root: &Path, program: &str, args: &[&str]) -> String {
    run_env(root, program, args, &[])
}

fn run_env(root: &Path, program: &str, args: &[&str], env: &[(&str, &str)]) -> String {
    let out = Command::new(program)
        .args(args)
        .envs(env.iter().copied())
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
    run(&root, "git", &["commit", "-qm", "Faster discount"]);
    // The author's run, so the review is by another session.
    run(
        &root,
        BIN,
        &["verify", "--base", "main", "--session", "author"],
    );
    root
}

#[test]
fn review_leads_with_blocks_and_gate_names_the_change_and_its_notes() {
    // Drops the guard and weakens the test, keeping the sentence.
    let code = "def discount(total):\n    if total >= 100:\n        return total - 10  # faster\n    return total\n";
    let test = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(50), 50)\n";
    let root = setup("names", code, test);
    let change = run(&root, "git", &["rev-parse", "--short=7", "HEAD^"]);
    let change = change.trim();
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
        ],
    );
    let mut lines = out
        .lines()
        .filter(|l| l.starts_with("vibecheck review of") || l.starts_with("BLOCKS"));
    let header = lines.next().unwrap_or_default().to_string();
    let blocks = lines.next().unwrap_or_default().to_string();
    assert!(
        header.contains(change) && header.contains("Faster discount"),
        "CLAIM-FAILED: the review does not name the change {change} \"Faster discount\": {header:?}\n{out}"
    );
    let first_after_header = out
        .lines()
        .skip_while(|l| !l.starts_with("vibecheck review of"))
        .nth(1)
        .unwrap_or_default();
    assert!(
        first_after_header.starts_with("BLOCKS: ") && blocks.contains("test"),
        "CLAIM-FAILED: a review with a blocking finding does not lead with BLOCKS: {first_after_header:?}\n{out}"
    );

    // vibecheck's run record and review are now on top of the change.
    let gate = run(&root, BIN, &["gate", "--base", "main"]);
    assert!(
        gate.contains(&format!("change: {change} \"Faster discount\""))
            && gate.contains("open (not counted)"),
        "CLAIM-FAILED: the gate does not name the change or list the review's open notes:\n{gate}"
    );

    // Plain submit finds the change's run past the review's commit too.
    let sent = run_env(
        &root,
        BIN,
        &["submit", "--ledger", "http://127.0.0.1:9"],
        &[("VIBECHECK_LEDGER_TOKEN", "test-token")],
    );
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        !sent.contains("no run of"),
        "CLAIM-FAILED: submit took vibecheck's review commit for the change:\n{sent}"
    );
}
