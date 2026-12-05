//! Claim `review-signs-a-guide-to-the-change` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
//!
//! `vibecheck review --guide <file.json>` signs the reviewing agent's guided
//! reading of the change into its records. The reviewer refuses a guide that
//! does not fit the change, every reader refuses one out of bounds, and the
//! guide never changes an outcome or a strength.

#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use vibecheck_core::evidence::{check, RawRecord};
use vibecheck_core::keys::signing_key_from_seed;

/// A change to a guide or record.
type Edit = dyn Fn(&mut Value);

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");
const NP_GUIDE: &str =
    "that the guide reads the change rightly: it is the reviewer's own words, and no outcome counts it";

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
    let root = std::env::temp_dir().join(format!("vibecheck-review-guide-{}", std::process::id()));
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

/// A guide that fits the change: lines 4 and 5 of price.py are the ones it added.
fn guide() -> Value {
    json!({
        "summary": "Orders of 100 or more now get 10 off; before, every order paid full price.",
        "stops": [
            { "path": "price.py", "start_line": 4, "end_line": 5, "title": "The discount edge",
              "why": "Orders of exactly 100 get the discount; 99 does not.", "claims": ["discount"] },
            { "path": "test_price.py", "start_line": 1, "end_line": 8, "title": "The test",
              "why": "Checks 150, 100 and 99, so it sees the edge move.", "claims": [] }
        ]
    })
}

/// The record re-signed after `edit`, checked by the shared checker:
/// its outcome and strength, or why it was refused.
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
    check(&raw, &[]).map(|v| format!("{} {:?}", v.outcome.as_str(), v.strength))
}

#[test]
fn a_review_signs_the_guide_checks_it_and_never_counts_it() {
    let s = setup();
    let (code, text) = s.run(BIN, &["verify", "--session", "author"]);
    assert_eq!(code, 0, "{text}");
    let file = s.0.join("guide.json");
    let file_arg = file.to_str().unwrap().to_string();
    misfit_guides_stop_the_review(&s, &file);

    let (code, text) = s.run(
        BIN,
        &["review", "--session", "reviewer", "--guide", &file_arg],
    );
    assert!(
        code == 0 || code == 1,
        "CLAIM-FAILED: review --guide did not run: {text}"
    );
    let (v, logs) = review_record(&s);
    assert_eq!(
        v["body"]["guide"],
        guide(),
        "CLAIM-FAILED: the record does not carry the guide"
    );
    let np = v["not_proven"].as_array().unwrap();
    assert!(np.iter().any(|l| l == NP_GUIDE), "CLAIM-FAILED: {np:?}");

    // The guide changes nothing a reader concludes.
    let with = recheck(&v, &logs, |_| {});
    assert!(with.is_ok(), "CLAIM-FAILED: {with:?}");
    let without = recheck(&v, &logs, |v| {
        v["body"].as_object_mut().unwrap().remove("guide");
        v["not_proven"]
            .as_array_mut()
            .unwrap()
            .retain(|l| l != NP_GUIDE);
    });
    assert_eq!(with, without, "CLAIM-FAILED: the guide changed the outcome");

    readers_refuse_guides_out_of_bounds(&v, &logs);
}

/// Guides that do not fit the change, or come from the author's own
/// session, stop the review before it runs. Leaves the good guide in `file`.
fn misfit_guides_stop_the_review(s: &Scratch, file: &Path) {
    let file_arg = file.to_str().unwrap().to_string();
    let write_guide = |g: &Value| std::fs::write(file, g.to_string()).unwrap();
    let cases: [(&str, &str, &Edit); 3] = [
        (
            "an untouched file",
            "not a file this change touched",
            &|g| g["stops"][0]["path"] = json!("vibecheck.toml"),
        ),
        (
            "lines past the end",
            "has 6 lines at the reviewed commit",
            &|g| g["stops"][0]["end_line"] = json!(7),
        ),
        ("an unknown claim", "has no claim nope", &|g| {
            g["stops"][0]["claims"] = json!(["nope"])
        }),
    ];
    for (what, says, edit) in cases {
        let mut g = guide();
        edit(&mut g);
        write_guide(&g);
        let (code, text) = s.run(
            BIN,
            &["review", "--session", "reviewer", "--guide", &file_arg],
        );
        assert!(
            code == 2 && text.contains(says),
            "CLAIM-FAILED: a guide naming {what} was not refused: {text}"
        );
    }
    write_guide(&guide());
    let (code, text) = s.run(
        BIN,
        &["review", "--session", "author", "--guide", &file_arg],
    );
    assert!(
        code == 2 && text.contains("the author's own session"),
        "CLAIM-FAILED: the author's own session wrote a guide: {text}"
    );
}

/// Every reader refuses a guide out of its bounds, or one the record does
/// not list under not proven.
fn readers_refuse_guides_out_of_bounds(v: &Value, logs: &BTreeMap<String, Vec<u8>>) {
    // Bounds count characters: 400 two-byte characters fit, 401 do not.
    fn at(ptr: &str, x: Value) -> impl Fn(&mut Value) + '_ {
        move |v: &mut Value| *v.pointer_mut(ptr).unwrap() = x.clone()
    }
    let ok = recheck(v, logs, at("/body/guide/summary", json!("é".repeat(400))));
    assert!(
        ok.is_ok(),
        "CLAIM-FAILED: a 400-character summary was refused: {ok:?}"
    );
    let max: u64 = 4 * 1024 * 1024;
    let ok = recheck(v, logs, at("/body/guide/stops/0/end_line", json!(max)));
    assert!(
        ok.is_ok(),
        "CLAIM-FAILED: the largest allowed line was refused: {ok:?}"
    );
    let bad = bad_guides(v);
    for (what, ptr, x) in bad {
        let r = recheck(v, logs, at(&ptr, x));
        assert!(
            r.is_err(),
            "CLAIM-FAILED: a guide with {what} was accepted: {r:?}"
        );
    }
}

/// Records whose guide is out of bounds, or not listed under not proven:
/// (what is wrong, where in the record, what goes there).
fn bad_guides(v: &Value) -> Vec<(&'static str, String, Value)> {
    let max: u64 = 4 * 1024 * 1024;
    let stop = guide()["stops"][0].clone();
    let s0 = "/body/guide/stops/0";
    // (what, where in the record, what goes there)
    vec![
        (
            "a 401-character summary",
            "/body/guide/summary".to_string(),
            json!("é".repeat(401)),
        ),
        ("a blank summary", "/body/guide/summary".into(), json!("  ")),
        ("no stops", "/body/guide/stops".into(), json!([])),
        (
            "nine stops",
            "/body/guide/stops".into(),
            json!(vec![stop.clone(); 9]),
        ),
        ("line 0", format!("{s0}/start_line"), json!(0)),
        ("start after end", format!("{s0}/start_line"), json!(6)),
        (
            "a line past the bound",
            format!("{s0}/end_line"),
            json!(max + 1),
        ),
        (
            "an 81-character title",
            format!("{s0}/title"),
            json!("t".repeat(81)),
        ),
        (
            "a 601-character why",
            format!("{s0}/why"),
            json!("w".repeat(601)),
        ),
        (
            "a bad claim id",
            format!("{s0}/claims"),
            json!(["Discount"]),
        ),
        (
            "a claim twice",
            format!("{s0}/claims"),
            json!(["discount", "discount"]),
        ),
        (
            "a path outside the repo",
            format!("{s0}/path"),
            json!("../price.py"),
        ),
        (
            "an unknown field",
            s0.into(),
            json!({ "note": "x" })
                .as_object()
                .map(|o| {
                    let mut st = stop.clone();
                    st.as_object_mut().unwrap().extend(o.clone());
                    st
                })
                .unwrap(),
        ),
        ("no not_proven line", "/not_proven".into(), {
            let mut np = v["not_proven"].clone();
            np.as_array_mut().unwrap().retain(|l| l != NP_GUIDE);
            np
        }),
    ]
}
