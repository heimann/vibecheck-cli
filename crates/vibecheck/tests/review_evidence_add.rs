//! Claim `review-records-reach-the-claims` (claims.toml). Kept in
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
    String::from_utf8_lossy(&out.stdout).into_owned()
}

const UT: &str = "import unittest\nIMPORT\n\nclass T(unittest.TestCase):\n    def test_it(self):\n        CHECK\n";

fn ut(import: &str, check: &str) -> String {
    UT.replace("IMPORT", import).replace("CHECK", check)
}

/// The claims main keeps and the branch leaves as worded.
const KEPT_CLAIMS: &str = r#"version = 0
[[claim]]
id = "discount"
says = "Small orders pay full price."
depends_on = ["price.py", "tax.py", "other.py"]
[claim.test]
run = "python3 -m unittest -q test_price"
files = ["test_price.py"]
fails_with = "AssertionError"
[[claim]]
id = "idle"
says = "Other returns one."
depends_on = ["other.py"]
[claim.test]
run = "python3 -m unittest -q test_other"
files = ["test_other.py"]
fails_with = "AssertionError"
[[claim]]
id = "selftest"
says = "The a test passes."
depends_on = ["test_a.py", "test_b.py"]
[claim.test]
run = "python3 -m unittest -q test_a"
files = ["test_a.py", "test_b.py"]
fails_with = "AssertionError"
"#;

/// `worded` as main has it.
const WORDED_BEFORE: &str = r#"[[claim]]
id = "worded"
says = "Other gives one."
depends_on = ["other.py"]
[claim.test]
run = "python3 -m unittest -q test_other"
files = ["test_other.py"]
fails_with = "AssertionError"
"#;

/// `worded` reworded, plus the two claims the branch adds.
const BRANCH_CLAIMS: &str = r#"[[claim]]
id = "worded"
says = "Other returns 1."
depends_on = ["other.py"]
[claim.test]
run = "python3 -m unittest -q test_other"
files = ["test_other.py"]
fails_with = "AssertionError"
[[claim]]
id = "fresh"
says = "Orders of 100 or more get 10 off."
depends_on = ["price.py", "tax.py", "style.py"]
[claim.test]
run = "python3 -m unittest -q test_fresh"
files = ["test_fresh.py"]
fails_with = "AssertionError"
[claim.review]
mutate = ["price.py", "tax.py"]
[[claim]]
id = "whole"
says = "Other still returns 1."
[claim.test]
run = "python3 -m unittest -q test_other"
files = ["test_other.py"]
fails_with = "AssertionError"
[claim.review]
mutate = ["other.py", "price.py", "tax.py"]
"#;

const CONFIG: &str = "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n";

/// Main keeps four claims. The branch edits price.py and tax.py (which
/// `discount` depends on), edits test_a.py (the `selftest` claim's own test,
/// which never counts as its code), rewords `worded`, and adds `fresh`
/// (mutate limited to price.py and tax.py) and `whole` (depends on everything,
/// mutate leaving out style.py, so no claim breaks style.py).
/// A second branch off main only edits notes.txt, which no claim depends on.
fn setup() -> PathBuf {
    let root = std::env::temp_dir().join(format!("vibecheck-evadd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let write = |p: &str, t: &str| std::fs::write(root.join("repo").join(p), t).unwrap();
    let git = |args: &[&str]| run(&root, "git", args);
    git(&["init", "-q", "-b", "main", "."]);
    write(".gitignore", ".vibecheck/\n__pycache__/\n");
    write("vibecheck.toml", CONFIG);
    write("price.py", "def discount(total):\n    return total\n");
    write("tax.py", "def tax(total):\n    return 0\n");
    write("other.py", "def other():\n    return 1\n");
    write("notes.txt", "notes\n");
    write(
        "test_price.py",
        &ut(
            "from price import discount",
            "self.assertEqual(discount(50), 50)",
        ),
    );
    write(
        "test_other.py",
        &ut("from other import other", "self.assertEqual(other(), 1)"),
    );
    write("test_a.py", &ut("", "self.assertTrue(True)"));
    write("test_b.py", &ut("", "self.assertTrue(True)"));
    write("claims.toml", &format!("{KEPT_CLAIMS}{WORDED_BEFORE}"));
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    git(&["checkout", "-qb", "docs"]);
    write("notes.txt", "more notes\n");
    git(&["commit", "-qam", "docs"]);
    git(&["checkout", "-q", "main"]);
    git(&["checkout", "-qb", "change"]);
    let new_price =
        "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n";
    write("price.py", new_price);
    write(
        "tax.py",
        "def tax(total):\n    if total > 1000:\n        return total // 20\n    return 0\n",
    );
    write("style.py", "def colour():\n    return 3\n");
    write("test_a.py", &ut("", "self.assertEqual(1 + 1, 2)"));
    write(
        "test_fresh.py",
        &ut(
            "from price import discount",
            "self.assertEqual(discount(150), 140)",
        ),
    );
    write("claims.toml", &format!("{KEPT_CLAIMS}{BRANCH_CLAIMS}"));
    git(&["add", "-A"]);
    git(&["commit", "-qm", "change"]);
    root
}

const EVERY: &str = "breaks only in lines this change added, never in code it left alone";
const KEPT: &str = "anything about the claim's code outside what this change touched (price.py, tax.py); it is a kept claim, attacked only there";
const MUTATE: &str = "anything about code outside [claim.review] mutate (price.py, tax.py), which the author chose to leave out";
const WHOLE_MUTATE: &str = "anything about code outside [claim.review] mutate (other.py, price.py, tax.py), which the author chose to leave out";
const NARROWED: &str = "that depends_on lists everything it depends on";
const NOTHING: &str = "this change adds or rewords no claims and touches no code a claim depends on, so there was nothing to attack";

fn lines(v: &serde_json::Value) -> Vec<String> {
    v["not_proven"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_string())
        .collect()
}

/// The `not_proven` lines a review adds after the fixed ones every review
/// record carries.
fn extras(v: &serde_json::Value) -> Vec<String> {
    lines(v)
        .into_iter()
        .skip(3)
        .filter(|l| {
            !l.ends_with("could not be judged")
                && !l.starts_with("that the reviewer is not the author")
        })
        .collect()
}

/// Each attacked claim's added lines must be exactly these, in this order.
fn wrong_extras<'a>(records: impl Fn(&str) -> Option<&'a serde_json::Value>) -> Vec<String> {
    let expected: [(&str, &[&str]); 4] = [
        ("discount", &[EVERY, KEPT, NARROWED]),
        ("worded", &[EVERY, NARROWED]),
        ("fresh", &[EVERY, MUTATE, NARROWED]),
        ("whole", &[EVERY, WHOLE_MUTATE]),
    ];
    expected
        .iter()
        .filter_map(|(id, want)| {
            let got = records(id).map(extras);
            (got.as_deref() != Some(&want.iter().map(|s| (*s).to_string()).collect::<Vec<_>>()[..]))
                .then(|| format!("{id}: {got:?}"))
        })
        .collect()
}

/// The review records `vibecheck evidence add` stored for a claim.
fn stored(root: &Path, id: &str) -> Vec<serde_json::Value> {
    let dir = root.join(format!("repo/.vibecheck/evidence/{id}"));
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| std::fs::read(e.unwrap().path().join("record.json")).ok())
        .map(|b| serde_json::from_slice::<serde_json::Value>(&b).unwrap())
        .filter(|v| v["kind"] == "review")
        .collect()
}

#[test]
fn a_review_that_finds_a_weak_test_makes_the_claim_broken() {
    let root = setup();
    run(&root, BIN, &["verify", "--session", "author"]);
    let out = run(
        &root,
        BIN,
        &["review", "--session", "reviewer", "--max-mutants", "6"],
    );
    let claims = run(&root, BIN, &["claims"]);
    let (discount, fresh, whole, worded) = (
        stored(&root, "discount"),
        stored(&root, "fresh"),
        stored(&root, "whole"),
        stored(&root, "worded"),
    );
    run(&root, "git", &["checkout", "-q", "docs"]);
    let docs = run(&root, BIN, &["review", "--session", "r2", "--base", "main"]);
    let _ = std::fs::remove_dir_all(&root);

    assert!(
        out.contains("-> broken"),
        "the review did not find the weak test: {out}"
    );
    let [discount] = discount.as_slice() else {
        panic!("CLAIM-FAILED: not exactly one review record was stored for discount: {out}");
    };
    assert_eq!(discount["outcome"], "broken", "{discount}");
    let line = claims
        .lines()
        .find(|l| l.contains("discount:"))
        .unwrap_or("");
    assert!(
        line.contains("broken"),
        "CLAIM-FAILED: vibecheck claims does not show the claim broken: {claims}"
    );
    let stored_one = |v: &'_ Vec<serde_json::Value>| match v.as_slice() {
        [one] => Some(one.clone()),
        _ => None,
    };
    let stored: Vec<(&str, Option<serde_json::Value>)> = vec![
        ("discount", Some(discount.clone())),
        ("worded", stored_one(&worded)),
        ("fresh", stored_one(&fresh)),
        ("whole", stored_one(&whole)),
    ];
    let wrong = wrong_extras(|id| {
        stored
            .iter()
            .find(|(i, _)| *i == id)
            .and_then(|(_, v)| v.as_ref())
    });
    assert!(
        wrong.is_empty(),
        "CLAIM-FAILED: the stored records misstate what they leave unproven: {wrong:?}"
    );
    assert!(
        docs.contains(NOTHING),
        "CLAIM-FAILED: a change touching no claimed code does not say there was nothing to attack: {docs}"
    );
}
