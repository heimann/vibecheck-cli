//! Claim `gate-counts-review-notes-as-the-review-shows-them` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::Path;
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

#[test]
fn gate_counts_untested_files_as_the_one_note_the_review_shows() {
    let root = std::env::temp_dir().join(format!("vibecheck-note-count-{}", std::process::id()));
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
    // New code in three files, which no claim depends on.
    for f in ["a.py", "b.py", "c.py"] {
        write(&root, f, "def f(x):\n    return x + 1\n");
    }
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "Add helpers"]);
    run(
        &root,
        BIN,
        &[
            "verify",
            "--base",
            "main",
            "--nothing-to-show",
            "helpers",
            "--session",
            "author",
        ],
    );
    let review = run(
        &root,
        BIN,
        &["review", "--session", "reviewer", "--base", "main"],
    );
    let shown = review
        .lines()
        .find_map(|l| l.trim().strip_prefix("findings: "))
        .and_then(|n| n.split(',').next())
        .unwrap_or_default()
        .to_string();
    let gate = run(&root, BIN, &["gate", "--base", "main"]);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        review.contains("no claim tests the new code in 3 files") && shown == "1",
        "the review did not show the three untested files as one note:\n{review}"
    );
    assert!(
        gate.contains("1 review note open (not counted)"),
        "CLAIM-FAILED: the gate counted the review's one note as more than one:\n{review}\n{gate}"
    );
}
