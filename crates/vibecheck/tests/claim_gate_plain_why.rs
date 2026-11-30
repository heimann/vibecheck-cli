//! Claim `gate-says-why-not-ready-plainly-with-a-next-step` (claims.toml).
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
required_strength = "shown"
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
    let root = std::env::temp_dir().join(format!("vibecheck-why-{name}-{}", std::process::id()));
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

/// The gate's text, and what its --json keeps.
fn gate(root: &Path) -> (String, String) {
    (
        run(root, BIN, &["gate", "--base", "main"]),
        run(root, BIN, &["gate", "--base", "main", "--json"]),
    )
}

#[test]
fn a_broken_claim_reads_plainly_with_what_to_do() {
    // Drops the guard and weakens the test, keeping the sentence.
    let code = "def discount(total):\n    if total >= 100:\n        return total - 10  # faster\n    return total\n";
    let test = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(50), 50)\n";
    let root = setup("broken", code, test);
    let (text, json) = gate(&root);
    let _ = std::fs::remove_dir_all(&root);
    let why: String = text
        .lines()
        .skip_while(|l| !l.starts_with("why not ready:"))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        text.contains("NOT READY") && text.contains("last run of this code: FAILED"),
        "the bad change should not be ready, with its failed run named:\n{text}"
    );
    assert!(
        why.contains("  - big is broken: a test of it fails on this code")
            && why.contains("next: fix the code and run vibecheck again"),
        "CLAIM-FAILED: the gate does not say plainly what is broken and what to do:\n{text}"
    );
    for word in [
        "attestation.json",
        ".vibecheck/",
        "a fix:",
        "bundle",
        "re_ran",
        "ledger receipt",
    ] {
        assert!(
            !why.contains(word),
            "CLAIM-FAILED: the gate's why-not-ready says {word:?}:\n{text}"
        );
    }
    // Every detail stays in --json.
    assert!(
        json.contains("a fix: test evidence") && json.contains("its result is fail"),
        "the --json reasons lost their detail:\n{json}"
    );
}

#[test]
fn a_reworded_claim_says_how_to_show_it_again() {
    // Rewords the claim and changes nothing else: its old record is for
    // the old wording, and this run cannot show it, since its test passes
    // on the code from before as well.
    let root = setup("reworded", BASE_CODE, BASE_TEST);
    let reworded = CLAIMS.replace("10 off", "ten off");
    write(&root, "claims.toml", &reworded);
    run(&root, "git", &["commit", "-qam", "Reword the claim"]);
    let v = run(
        &root,
        BIN,
        &[
            "verify",
            "--base",
            "main",
            "--nothing-to-show",
            "rewords the claim",
        ],
    );
    eprintln!("VERIFY:\n{v}");
    let (text, _) = gate(&root);
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        text.contains("NOT READY"),
        "a reworded claim that is not shown again should not be ready:\n{text}"
    );
    assert!(
        text.contains("  - big still needs evidence that")
            && text.contains("next: show big again: run vibecheck verify --base <a commit from before the claim existed>"),
        "CLAIM-FAILED: the gate does not say how to show the reworded claim again:\n{text}"
    );
}
