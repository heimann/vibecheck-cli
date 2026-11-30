//! `vibecheck review` end to end through the real binary: a claim whose test
//! misses a boundary must come out broken, the fixed test must come out
//! reviewed with the earlier finding marked fixed, and a review in the
//! author's own session must never earn "reviewed".

#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Scratch {
    fn repo(&self) -> PathBuf {
        self.0.join("repo")
    }

    fn run(&self, program: &str, args: &[&str]) -> (i32, String) {
        let out = Command::new(program)
            .args(args)
            .current_dir(self.repo())
            .env("HOME", self.0.join("home"))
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
        (out.status.code().unwrap(), text)
    }

    fn git(&self, args: &[&str]) {
        let (code, text) = self.run("git", args);
        assert_eq!(code, 0, "git {args:?}: {text}");
    }

    fn write(&self, path: &str, text: &str) {
        std::fs::write(self.repo().join(path), text).unwrap();
    }

    fn json(&self, rel: &Path) -> Value {
        serde_json::from_slice(&std::fs::read(self.repo().join(rel)).unwrap()).unwrap()
    }
}

const CONFIG: &str = "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"tests\"\nkind = \"test\"\nrun = \"python3 -m unittest -q\"\nrequired = true\n";

const CLAIMS: &str = "version = 0\n[[claim]]\nid = \"discount\"\nsays = \"Orders of 100 or more get 10 off; smaller orders pay full price.\"\ndepends_on = [\"price.py\"]\n[claim.test]\nrun = \"python3 -m unittest -q test_price\"\nfiles = [\"test_price.py\"]\nfails_with = \"AssertionError\"\n";

const PRICE: &str =
    "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n";

const WEAK_TEST: &str = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n";

const BOUNDARY: &str = "\n    def test_boundary(self):\n        self.assertEqual(discount(100), 90)\n        self.assertEqual(discount(99), 99)\n";

fn setup() -> Scratch {
    let root = std::env::temp_dir().join(format!("vibecheck-review-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let s = Scratch(root);
    s.git(&["init", "-q", "-b", "main", "."]);
    s.write(".gitignore", ".vibecheck/\n__pycache__/\n");
    s.write("vibecheck.toml", CONFIG);
    s.write("price.py", "def discount(total):\n    return total\n");
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "base"]);
    s.git(&["checkout", "-qb", "change"]);
    s.write("price.py", PRICE);
    s.write("test_price.py", WEAK_TEST);
    s.write("claims.toml", CLAIMS);
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "discount"]);
    s
}

fn record(s: &Scratch, dir: &str) -> Value {
    s.json(&Path::new(dir).join("evidence/discount/record.json"))
}

#[test]
fn a_weak_test_is_broken_then_fixed_and_self_review_never_counts() {
    let s = setup();
    let (code, text) = s.run(BIN, &["verify", "--session", "author"]);
    assert_eq!(code, 0, "{text}");

    // The test never tries 100 itself, so moving the boundary goes unnoticed.
    let (code, text) = s.run(BIN, &["review", "--session", "reviewer"]);
    assert_eq!(code, 1, "{text}");
    let dirs: Vec<_> = std::fs::read_dir(s.repo().join(".vibecheck/review"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(dirs.len(), 1, "{dirs:?}");
    let first = format!(".vibecheck/review/{}", dirs[0]);
    let rec = record(&s, &first);
    assert_eq!(rec["outcome"], "broken");
    assert!(rec["strength"].is_null());
    let survived: Vec<&Value> = rec["body"]["mutants"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["result"] == "survived")
        .collect();
    // A test of 150 alone cannot tell where the edge is, or that it exists.
    let mut afters: Vec<&str> = survived
        .iter()
        .map(|m| {
            m["description"]
                .as_str()
                .unwrap()
                .split("changed it to ")
                .nth(1)
                .unwrap()
        })
        .collect();
    afters.sort_unstable();
    assert_eq!(
        afters,
        vec![
            "`if True:` (force-branch)",
            "`if total > 100:` (boundary)",
            "`if total >= 101:` (number)",
            "`if total >= 99:` (number)",
        ],
        "{rec}"
    );
    let weak_ids = open_weak_findings(&s, &first);
    assert_eq!(weak_ids.len(), 4);

    // A test of the boundary notices the same break, and the finding closes.
    let fixed_test = format!("{WEAK_TEST}{BOUNDARY}");
    s.write("test_price.py", &fixed_test);
    s.git(&["commit", "-qam", "boundary"]);
    let (code, text) = s.run(BIN, &["verify", "--session", "author"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = s.run(BIN, &["review", "--session", "reviewer"]);
    assert_eq!(code, 0, "{text}");
    let second = latest_review(&s, &dirs[0]);
    let rec = record(&s, &second);
    assert_eq!(rec["outcome"], "holds");
    assert_eq!(rec["strength"], "reviewed");
    assert_fixed(&s, &second, &weak_ids);

    // The author reviewing its own change shows nothing either way.
    let (code, _) = s.run(
        BIN,
        &["review", "--session", "author", "--out", ".vibecheck/self"],
    );
    assert_eq!(code, 1);
    let rec = record(&s, ".vibecheck/self");
    assert_eq!(rec["outcome"], "inconclusive");
    assert_eq!(rec["body"]["same_session"], true);
    let (code, _) = s.run(BIN, &["review", "--out", ".vibecheck/anon"]);
    assert_eq!(code, 1);
    assert_eq!(record(&s, ".vibecheck/anon")["outcome"], "inconclusive");
}

/// Ids of the weak-test findings in a review's report, all of them open.
fn open_weak_findings(s: &Scratch, dir: &str) -> Vec<String> {
    let report = s.json(&Path::new(dir).join("report.json"));
    let weak: Vec<&Value> = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["kind"] == "weak-test")
        .collect();
    assert!(weak.iter().all(|f| f["status"] == "open"));
    weak.iter()
        .map(|f| f["id"].as_str().unwrap().to_string())
        .collect()
}

/// Each finding is fixed, citing a log of this review in which a test failed.
fn assert_fixed(s: &Scratch, dir: &str, ids: &[String]) {
    let report = s.json(&Path::new(dir).join("report.json"));
    for id in ids {
        let f = report["findings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["id"] == id.as_str())
            .unwrap();
        assert_eq!(f["status"], "fixed", "{f}");
        let log = f["evidence"][0].as_str().unwrap();
        assert!(std::fs::read_to_string(s.repo().join(dir).join(log))
            .unwrap()
            .contains("FAILED (failures="));
    }
}

fn latest_review(s: &Scratch, not: &str) -> String {
    let other = std::fs::read_dir(s.repo().join(".vibecheck/review"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .find(|d| d != not && !d.starts_with('.'))
        .unwrap();
    format!(".vibecheck/review/{other}")
}
