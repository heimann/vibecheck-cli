//! Claim `review-records-each-break-line` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
//!
//! A real `vibecheck review` must record, for each break, the 1-based line it
//! broke in the head version of the file, and every reader must refuse a
//! record whose line is not one, while still reading records without it.

#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use vibecheck_core::evidence::{check, RawRecord};
use vibecheck_core::keys::signing_key_from_seed;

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
}

const CONFIG: &str = "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"tests\"\nkind = \"test\"\nrun = \"python3 -m unittest -q\"\nrequired = true\n";

const CLAIMS: &str = "version = 0\n[[claim]]\nid = \"discount\"\nsays = \"Orders of 100 or more get 10 off; smaller orders pay full price.\"\ndepends_on = [\"price.py\"]\n[claim.test]\nrun = \"python3 -m unittest -q test_price\"\nfiles = [\"test_price.py\"]\nfails_with = \"AssertionError\"\n";

/// The base already has lines 1 to 3; the change adds lines 4 and 5 below
/// them and keeps line 6, so a line counted in the diff, from the start of
/// the change, or in the base version would differ from the head's.
const BASE: &str = "# prices\n\ndef discount(total):\n    return total\n";
const HEAD: &str = "# prices\n\ndef discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n";

const TEST: &str = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_edges(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(100), 90)\n        self.assertEqual(discount(99), 99)\n";

fn setup() -> Scratch {
    let root = std::env::temp_dir().join(format!("vibecheck-mutant-line-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let s = Scratch(root);
    s.git(&["init", "-q", "-b", "main", "."]);
    s.write(".gitignore", ".vibecheck/\n__pycache__/\n");
    s.write("vibecheck.toml", CONFIG);
    s.write("price.py", BASE);
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "base"]);
    s.git(&["checkout", "-qb", "change"]);
    s.write("price.py", HEAD);
    s.write("test_price.py", TEST);
    s.write("claims.toml", CLAIMS);
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "discount"]);
    s
}

/// The review's record for `discount`, with every file it lists.
fn review_record(s: &Scratch) -> (Value, BTreeMap<String, Vec<u8>>) {
    let reviews = s.repo().join(".vibecheck/review");
    let dir = std::fs::read_dir(&reviews)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| !p.file_name().unwrap().to_str().unwrap().starts_with('.'))
        .unwrap()
        .join("evidence/discount");
    let v: Value =
        serde_json::from_slice(&std::fs::read(dir.join("record.json")).unwrap()).unwrap();
    let logs = v["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| {
            let p = l["path"].as_str().unwrap().to_string();
            let bytes = std::fs::read(Path::new(&dir).join(&p)).unwrap();
            (p, bytes)
        })
        .collect();
    (v, logs)
}

/// The record re-signed after `edit`, checked by the shared checker.
fn recheck(
    v: &Value,
    logs: &BTreeMap<String, Vec<u8>>,
    edit: impl Fn(&mut Value),
) -> Result<String, String> {
    let mut v = v.clone();
    v.as_object_mut().unwrap().remove("signature");
    edit(&mut v);
    let bytes = vibecheck_reviewer::review::signed(v, &signing_key_from_seed([9; 32])).unwrap();
    let raw = RawRecord {
        origin: "test".into(),
        bytes,
        logs: logs.clone(),
        receipt: None,
    };
    check(&raw, &[]).map(|v| v.outcome.as_str().to_string())
}

#[test]
fn each_break_records_its_head_line_and_readers_check_it() {
    let s = setup();
    let (code, text) = s.run(BIN, &["verify", "--session", "author"]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = s.run(BIN, &["review", "--session", "reviewer"]);
    assert!(code == 0 || code == 1, "{text}");
    let (v, logs) = review_record(&s);
    let mutants = v["body"]["mutants"].as_array().unwrap();
    assert!(!mutants.is_empty(), "{v}");

    let head: Vec<&str> = HEAD.lines().collect();
    let mut lines = Vec::new();
    for m in mutants {
        let Some(line) = m["line"].as_u64() else {
            panic!("CLAIM-FAILED: a break's record has no line: {m}");
        };
        // The line it names holds the code the description says it took.
        let took = m["description"]
            .as_str()
            .unwrap()
            .split("took `")
            .nth(1)
            .and_then(|t| t.split('`').next())
            .unwrap();
        let at = head.get(line as usize - 1).map(|l| l.trim());
        assert_eq!(
            at,
            Some(took.trim()),
            "CLAIM-FAILED: line {line} of the head is not the line the break took: {m}"
        );
        lines.push(line);
    }
    lines.sort_unstable();
    lines.dedup();
    assert_eq!(
        lines,
        [4, 5],
        "CLAIM-FAILED: breaks only on the added lines 4 and 5"
    );

    // The record as written reads; so does one written before lines were kept.
    let as_written = recheck(&v, &logs, |_| {});
    assert!(as_written.is_ok(), "CLAIM-FAILED: {as_written:?}");
    let without = recheck(&v, &logs, |v| {
        for m in v["body"]["mutants"].as_array_mut().unwrap() {
            m.as_object_mut().unwrap().remove("line");
        }
    });
    assert_eq!(
        without, as_written,
        "CLAIM-FAILED: a record without lines reads differently"
    );

    // A line that cannot be one makes the record invalid, as a bad hash does.
    // The bound in limits.rs (MAX_MUTANT_LINE), written out so this file
    // still builds on code without it.
    let max: u64 = 4 * 1024 * 1024;
    for bad in [json!(0), json!(max + 1), json!(-1), json!("4"), json!(true)] {
        let r = recheck(&v, &logs, |v| v["body"]["mutants"][0]["line"] = bad.clone());
        assert!(
            r.is_err(),
            "CLAIM-FAILED: a break at line {bad} was accepted: {r:?}"
        );
    }
    let r = recheck(&v, &logs, |v| v["body"]["mutants"][0]["line"] = json!(max));
    assert!(
        r.is_ok(),
        "CLAIM-FAILED: the largest allowed line was refused: {r:?}"
    );
}
