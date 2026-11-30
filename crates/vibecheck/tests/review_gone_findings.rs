//! Claim `review-drops-findings-whose-code-is-gone` (claims.toml). Kept in
//! its own file so vibecheck can copy it onto the old code and see it fail
//! there.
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
run = "python3 -m unittest -q test_big"
files = ["test_big.py"]
fails_with = "AssertionError"
"#;

// Checks 150 and 50 only, so moving the boundary at 100 gets past it.
const TEST: &str = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(50), 50)\n";

const FIRST: &str =
    "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n";

fn write(root: &Path, p: &str, t: &str) {
    std::fs::write(root.join("repo").join(p), t).unwrap();
}

fn setup() -> PathBuf {
    let root = std::env::temp_dir().join(format!("vibecheck-gone-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main", "."]);
    write(&root, ".gitignore", ".vibecheck/\n__pycache__/\n");
    write(
        &root,
        "price.py",
        "def discount(total):\n    return total\n",
    );
    write(&root, "vibecheck.toml", "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n");
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "base"]);
    run(&root, "git", &["checkout", "-qb", "change"]);
    write(&root, "price.py", FIRST);
    write(&root, "test_big.py", TEST);
    write(&root, "claims.toml", CLAIMS);
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "change"]);
    root
}

fn review(root: &Path, out_dir: &str) -> (Vec<Value>, String) {
    let out = run(
        root,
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
            out_dir,
        ],
    );
    let report = std::fs::read(root.join("repo").join(out_dir).join("report.json"))
        .ok()
        .map(|b| serde_json::from_slice::<Value>(&b).unwrap());
    let findings = report
        .and_then(|r| r["findings"].as_array().cloned())
        .unwrap_or_default();
    (findings, out)
}

fn weak(findings: &[Value]) -> Vec<Value> {
    findings
        .iter()
        .filter(|f| f["kind"] == "weak-test")
        .cloned()
        .collect()
}

#[test]
fn a_finding_whose_break_can_no_longer_be_made_is_gone_and_blocks_nothing() {
    let root = setup();
    let first = run(&root, "git", &["rev-parse", "HEAD"]).trim().to_string();
    let (found, out) = review(&root, &format!(".vibecheck/review/{first}"));
    let earlier = weak(&found);
    // The boundary moves; the line the earlier break changed is no longer there.
    write(
        &root,
        "price.py",
        "def discount(total):\n    if 100 <= total:\n        return total - 10\n    return total\n",
    );
    run(&root, "git", &["commit", "-qam", "boundary reworded"]);
    let (now, again) = review(&root, ".vibecheck/r2");
    let _ = std::fs::remove_dir_all(&root);

    assert!(
        earlier
            .iter()
            .any(|f| f["says"].as_str().unwrap_or("").contains(">= 100")),
        "CLAIM-FAILED: the first review raised no weak-test finding on the boundary: {out}"
    );
    for e in &earlier {
        let id = &e["id"];
        let Some(f) = now.iter().find(|f| &f["id"] == id) else {
            panic!("CLAIM-FAILED: the re-review dropped earlier finding {id} silently: {again}");
        };
        assert!(
            f["status"] == "gone" && f["blocking"] == false,
            "CLAIM-FAILED: an earlier finding whose line is gone reads {}: {again}",
            f
        );
    }
}
