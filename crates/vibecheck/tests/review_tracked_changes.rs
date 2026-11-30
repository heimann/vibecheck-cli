//! Claim `review-ignores-runs-that-change-tracked-files` (claims.toml). Kept in
//! its own file so vibecheck can copy it onto the old code and see it fail there.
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

/// `noisy`'s test notes each failure in the tracked seen.txt, as a
/// simulation keeps a failing seed. `quiet`'s test never calls the code: it
/// only checks seen.txt is empty, so it can only fail if `noisy`'s run leaked.
const CLAIMS: &str = r#"version = 0
[[claim]]
id = "noisy"
says = "Orders of 100 or more get 10 off."
depends_on = ["price.py"]
[claim.test]
run = "python3 -m unittest -q test_noisy"
files = ["test_noisy.py"]
fails_with = "AssertionError"
[[claim]]
id = "quiet"
says = "Nothing was noted."
depends_on = ["price.py"]
[claim.test]
run = "python3 -m unittest -q test_quiet"
files = ["test_quiet.py"]
fails_with = "AssertionError"
"#;

const NOISY: &str = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        r = discount(150)\n        if r != 140:\n            open('seen.txt', 'a').write('failed\\n')\n        self.assertEqual(r, 140)\n";

const QUIET: &str = "import unittest\n\nclass T(unittest.TestCase):\n    def test_empty(self):\n        self.assertEqual(open('seen.txt').read(), '')\n";

fn setup() -> PathBuf {
    let root = std::env::temp_dir().join(format!("vibecheck-tracked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let write = |p: &str, t: &str| std::fs::write(root.join("repo").join(p), t).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main", "."]);
    write(".gitignore", ".vibecheck/\n__pycache__/\n");
    write("vibecheck.toml", "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n");
    write("seen.txt", "");
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "base"]);
    run(&root, "git", &["checkout", "-qb", "change"]);
    write(
        "price.py",
        "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n",
    );
    write("test_noisy.py", NOISY);
    write("test_quiet.py", QUIET);
    write("claims.toml", CLAIMS);
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "change"]);
    root
}

fn results(dir: &Path, id: &str) -> Option<Vec<String>> {
    let bytes = std::fs::read(dir.join(format!("evidence/{id}/record.json"))).ok()?;
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    Some(
        v["body"]["mutants"]
            .as_array()?
            .iter()
            .map(|m| m["result"].as_str().unwrap_or("").to_string())
            .collect(),
    )
}

#[test]
fn a_run_that_changes_tracked_files_is_not_counted_and_does_not_leak() {
    let root = setup();
    let args = [
        "review",
        "--session",
        "r",
        "--max-mutants",
        "6",
        "--out",
        ".vibecheck/r",
    ];
    let out = run(&root, BIN, &args);
    let dir = root.join("repo/.vibecheck/r");
    let (noisy, quiet) = (results(&dir, "noisy"), results(&dir, "quiet"));
    let _ = std::fs::remove_dir_all(&root);
    let (Some(noisy), Some(quiet)) = (noisy, quiet) else {
        panic!("CLAIM-FAILED: the review stopped instead of finishing: {out}");
    };
    assert!(
        noisy.iter().any(|r| r == "unclear") && !noisy.iter().any(|r| r == "killed"),
        "CLAIM-FAILED: a run that changed a tracked file was counted: {noisy:?}"
    );
    assert!(
        !quiet.is_empty() && quiet.iter().all(|r| r == "survived"),
        "CLAIM-FAILED: a tracked file one test changed reached the next test: {quiet:?}"
    );
}
