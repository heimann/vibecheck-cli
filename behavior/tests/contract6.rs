//! Contract 6 for comparison evidence: a claim unchanged since the base
//! declares nothing, so its record is broken by any difference; and a
//! claims.toml using any of the claim tables main accepts is read.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck-behavior");

const PROGRAM: &str = "#!/bin/sh\nn=$(sed 's/.*\"n\":\\([0-9]*\\).*/\\1/' \"$1\")\nlabel=small\n[ \"$n\" -gt 500 ] && label=big\nprintf '{\"label\":\"%s\"}\\n' \"$label\"\n";

const CONFIG: &str = r#"version = 0
[env]
pass = ["PATH"]
[harness]
run = "./prog.sh \"$VIBECHECK_BEHAVIOR_INPUT\""
[[inputs]]
kind = "generate"
name = "numbers"
count = 150
seed = 1
template = { n = { int = [0, 1000] } }
[[category]]
name = "label"
paths = ["stdout.label"]
"#;

// Every optional table main's claims parser accepts.
const CLAIMS: &str = r#"version = 0
[[claim]]
id = "labels"
says = "Numbers above the threshold are big."
[claim.compare]
declared = ["label"]

[[claim]]
id = "proved"
says = "The core is proved."
depends_on = ["core/**"]
[claim.proof]
crate = "core"
functions = ["decide"]
assumes = []

[[claim]]
id = "watched"
says = "It holds in production."
[claim.runtime]
probes = ["p"]
min_observations = 1

[[claim]]
id = "reviewed"
says = "Its tests notice breaks."
[claim.review]
mutate = ["prog.sh"]
"#;

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

#[test]
fn an_unchanged_claim_is_broken_by_any_difference() {
    let dir = std::env::temp_dir().join(format!("vb-c6-{}", std::process::id()));
    let out = dir.with_extension("out");
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.email", "t@example.com"]);
    git(&dir, &["config", "user.name", "t"]);
    fs::write(dir.join("prog.sh"), PROGRAM).unwrap();
    Command::new("chmod")
        .arg("+x")
        .arg(dir.join("prog.sh"))
        .status()
        .unwrap();
    fs::write(dir.join("behavior.toml"), CONFIG).unwrap();
    fs::write(dir.join("claims.toml"), CLAIMS).unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    let base = git(&dir, &["rev-parse", "HEAD"]);
    // The label changes, and the claim that lists it is the same as before.
    fs::write(dir.join("prog.sh"), PROGRAM.replace("-gt 500", "-gt 600")).unwrap();
    git(&dir, &["commit", "-q", "-am", "move the threshold"]);

    let run = Command::new(BIN)
        .args(["compare", "--base", &base, "--out"])
        .arg(&out)
        .current_dir(&dir)
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        !stderr.contains("claims.toml"),
        "CLAIM-FAILED: a claims.toml with every claim table was not read: {stderr}"
    );
    assert_eq!(run.status.code(), Some(1), "CLAIM-FAILED: {stderr}");
    let text = fs::read_to_string(out.join("evidence/labels/record.json"))
        .unwrap_or_else(|_| panic!("CLAIM-FAILED: no record for the unchanged claim"));
    let record: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(record["outcome"], "broken", "CLAIM-FAILED: {record}");
    assert_eq!(
        record["strength"], "shown_broadly",
        "CLAIM-FAILED: {record}"
    );
    let diffs = record["body"]["differences"].as_array().unwrap();
    assert!(!diffs.is_empty(), "CLAIM-FAILED: no differences recorded");
    assert!(
        diffs
            .iter()
            .all(|d| d["category"] == "label" && d["declared"] == false),
        "CLAIM-FAILED: an unchanged claim declared a difference: {record}"
    );
    // Claims without [claim.compare] get no comparison record.
    assert!(!out.join("evidence/proved").exists());
    fs::remove_dir_all(&dir).ok();
    fs::remove_dir_all(&out).ok();
}
