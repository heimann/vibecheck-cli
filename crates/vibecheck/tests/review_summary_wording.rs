//! Claim `review-summary-reads-plainly` (claims.toml). Kept in its own file
//! so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::{Path, PathBuf};
use std::process::Command;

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

const BASE_CODE: &str =
    "def discount(total):\n    if total < 0:\n        raise ValueError(total)\n    return total\n";
const BASE_TEST: &str = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(50), 50)\n        with self.assertRaises(ValueError):\n            discount(-1)\n";

fn write(root: &Path, p: &str, t: &str) {
    std::fs::write(root.join("repo").join(p), t).unwrap();
}

/// The review's output for a change that writes `code` and `test` on top of
/// a base with the claim, after the author's verify.
fn review(name: &str, code: &str, test: &str) -> String {
    review_with(name, code, &[("test_big.py", test)])
}

fn review_with(name: &str, code: &str, files: &[(&str, &str)]) -> String {
    let root: PathBuf =
        std::env::temp_dir().join(format!("vibecheck-wording-{name}-{}", std::process::id()));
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
    for (p, t) in files {
        write(&root, p, t);
    }
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "change"]);
    run(
        &root,
        BIN,
        &["verify", "--base", "main", "--session", "author"],
    );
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
    let _ = std::fs::remove_dir_all(&root);
    out
}

#[test]
fn the_review_summary_reads_plainly() {
    // Drops the guard and weakens the test: blocked.
    let bad = review(
        "bad",
        "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n",
        "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(50), 50)\n",
    );
    let wrong: Vec<&str> = [
        ("BLOCKS:", true),
        (
            "big: not judged, because this change edited its test\n",
            true,
        ),
        ("one of them the BLOCKS line above", true),
        (": none", false),
        (" open)", false),
        ("(exit ", false),
    ]
    .iter()
    .filter(|(text, want)| bad.contains(text) != *want)
    .map(|(text, _)| *text)
    .collect();
    assert!(
        wrong.is_empty(),
        "CLAIM-FAILED: the blocked review's summary gets these wrong: {wrong:?}\n{bad}"
    );
    // Keeps the guard and adds a discount with a new claim and test: the
    // review writes records and commits them.
    let good = review_with(
        "good",
        "def discount(total):\n    if total < 0:\n        raise ValueError(total)\n    if total >= 100:\n        return total - 10\n    return total\n",
        &[
            ("claims.toml", &format!("{CLAIMS}[[claim]]\nid = \"off\"\nsays = \"Orders of 100 or more get 10 off.\"\ndepends_on = [\"price.py\"]\n[claim.test]\nrun = \"python3 -m unittest -q test_off\"\nfiles = [\"test_off.py\"]\nfails_with = \"AssertionError\"\n")),
            ("test_off.py", "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_off(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(100), 90)\n        self.assertEqual(discount(99), 99)\n"),
        ],
    );
    let wrong: Vec<&str> = [
        ("Review committed.", true),
        ("evidence: ", false),
        ("committed as", false),
    ]
    .iter()
    .filter(|(text, want)| good.contains(text) != *want)
    .map(|(text, _)| *text)
    .collect();
    assert!(
        wrong.is_empty(),
        "CLAIM-FAILED: the committed review's summary gets these wrong: {wrong:?}\n{good}"
    );
}
