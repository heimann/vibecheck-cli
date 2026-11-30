//! Claim `review-untested-code-is-a-note` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

fn run(root: &Path, program: &str, args: &[&str]) -> (bool, String) {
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
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

const CLAIMS: &str = r#"version = 0
[[claim]]
id = "big"
says = "Orders of 100 or more get 10 off."
depends_on = ["price.py"]
[claim.test]
run = "python3 -m unittest -q test_big"
files = ["test_big.py"]
fails_with = "AssertionError"
"#;

#[test]
fn new_code_no_claim_tests_is_a_note_and_never_blocks() {
    let root = std::env::temp_dir().join(format!("vibecheck-note-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let write = |p: &str, t: &str| std::fs::write(root.join("repo").join(p), t).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main", "."]);
    write(".gitignore", ".vibecheck/\n__pycache__/\n");
    write(
        "price.py",
        "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n",
    );
    write("test_big.py", "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(100), 90)\n        self.assertEqual(discount(99), 99)\n");
    write("claims.toml", CLAIMS);
    write("vibecheck.toml", "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n");
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "base"]);
    run(&root, "git", &["checkout", "-qb", "change"]);
    // Two new files of code that no claim depends on.
    write("probe.py", "def boot_id(n):\n    return n + 1\n");
    write(
        "audit.py",
        "def note(x):\n    if x > 0:\n        return x\n    return 0\n",
    );
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "live use"]);
    let (ok, out) = run(
        &root,
        BIN,
        &[
            "review",
            "--session",
            "r",
            "--base",
            "main",
            "--out",
            ".vibecheck/r",
        ],
    );
    let _ = std::fs::remove_dir_all(&root);
    let under: Vec<&str> = out
        .lines()
        .skip_while(|l| !l.starts_with("findings: "))
        .skip(1)
        .take_while(|l| !l.starts_with("report: "))
        .collect();
    let counted = out
        .lines()
        .find_map(|l| l.strip_prefix("findings: "))
        .and_then(|l| l.split(|c: char| !c.is_ascii_digit()).next())
        .and_then(|n| n.parse::<usize>().ok());
    let mut wrong = Vec::new();
    if out.contains("BLOCKS") || !ok {
        wrong.push("untested new code blocks the review");
    }
    if !out.contains("Note: no claim tests the new code in 2 files: ") {
        wrong.push("untested new code is not one note naming both files");
    }
    if counted != Some(under.len()) {
        wrong.push("the findings count is not the number of lines shown");
    }
    assert!(
        wrong.is_empty(),
        "CLAIM-FAILED: {wrong:?} (exit ok: {ok})\n{out}"
    );
}
