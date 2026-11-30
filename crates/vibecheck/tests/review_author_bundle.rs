//! Claim `review-carries-the-author-bundle` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;
use vibecheck_core::digest::sha256_hex;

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

const TEST: &str = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(50), 50)\n";

fn setup(name: &str) -> PathBuf {
    let root =
        std::env::temp_dir().join(format!("vibecheck-abundle-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let write = |p: &str, t: &str| std::fs::write(root.join("repo").join(p), t).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main", "."]);
    write(".gitignore", ".vibecheck/\n__pycache__/\n");
    write("price.py", "def discount(total):\n    return total\n");
    write("vibecheck.toml", "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n");
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "base"]);
    run(&root, "git", &["checkout", "-qb", "change"]);
    write("notes.txt", "n\n");
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "notes"]);
    write(
        "price.py",
        "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n",
    );
    write("test_big.py", TEST);
    write("claims.toml", CLAIMS);
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "change"]);
    root
}

struct Review {
    out: String,
    record: Option<Value>,
    copied: Option<Vec<u8>>,
}

fn review(root: &Path, base: &str, out_dir: &str) -> Review {
    let (_, out) = run(
        root,
        BIN,
        &[
            "review",
            "--session",
            "r",
            "--base",
            base,
            "--max-mutants",
            "1",
            "--out",
            out_dir,
        ],
    );
    let dir = root.join("repo").join(out_dir).join("evidence/big");
    Review {
        out,
        record: std::fs::read(dir.join("record.json"))
            .ok()
            .map(|b| serde_json::from_slice(&b).unwrap()),
        copied: std::fs::read(dir.join("logs/author-bundle.json")).ok(),
    }
}

/// Whether the record names the author bundle in its body and its logs, with
/// the sha256 of `bytes`.
fn names(record: &Value, bytes: &[u8]) -> bool {
    let sha = sha256_hex(bytes);
    let body = &record["body"]["author_bundle"];
    let listed = record["logs"].as_array().is_some_and(|logs| {
        logs.iter()
            .any(|l| l["path"] == "logs/author-bundle.json" && l["sha256"] == sha.as_str())
    });
    body["log_path"] == "logs/author-bundle.json" && body["log_sha256"] == sha.as_str() && listed
}

#[test]
fn the_review_attaches_the_author_bundle_only_when_it_matches() {
    let root = setup("main");
    let notes = run(&root, "git", &["rev-parse", "HEAD~1"])
        .1
        .trim()
        .to_string();
    let (verified, verify_out) = run(&root, BIN, &["verify", "--base", "main"]);
    let bundle_path = std::fs::read_dir(root.join("repo/.vibecheck/out"))
        .into_iter()
        .flatten()
        .map(|e| e.unwrap().path().join("attestation.json"))
        .find(|p| p.exists())
        .unwrap_or_default();
    let bundle = std::fs::read(&bundle_path).ok();
    let good = review(&root, "main", ".vibecheck/r1");
    let (added, added_out) = run(
        &root,
        BIN,
        &["evidence", "add", ".vibecheck/r1/evidence/big"],
    );
    // Another base: the author's bundle says main, the review says `notes`.
    let other_base = review(&root, &notes, ".vibecheck/r2");
    // An edited bundle is not authentic.
    if let Some(b) = &bundle {
        let text = String::from_utf8_lossy(b).replacen("\"base_commit\"", "\"base_commit\" ", 1);
        std::fs::write(&bundle_path, text).unwrap();
    }
    let edited = review(&root, "main", ".vibecheck/r3");
    let _ = std::fs::remove_dir_all(&root);

    let Some(bundle) = bundle else {
        panic!("CLAIM-FAILED: verify made no bundle (passed {verified}): {verify_out}");
    };
    let Some(record) = good.record else {
        panic!("CLAIM-FAILED: the review wrote no record: {}", good.out);
    };
    assert!(
        good.copied.as_deref() == Some(bundle.as_slice()) && names(&record, &bundle),
        "CLAIM-FAILED: the record does not carry the author's bundle: {record}"
    );
    assert!(
        added,
        "CLAIM-FAILED: vibecheck's own record check refused the record with the author's bundle: {added_out}"
    );
    for (what, r) in [("on another base", other_base), ("edited", edited)] {
        let Some(record) = r.record else {
            panic!("CLAIM-FAILED: the review {what} wrote no record: {}", r.out);
        };
        assert!(
            r.copied.is_none() && record["body"].get("author_bundle").is_none(),
            "CLAIM-FAILED: the review attached an author bundle that was {what}: {record}"
        );
    }
}
