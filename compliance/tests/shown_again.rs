//! A kept claim whose edited test fails on the old code is shown again
//! (vibecheck-core `KeptRecord::shown_again`). The audit pack must accept
//! that run, re-check the edited test's run on the old code offline, and not
//! name the claim as old cases only, while still naming the other kept
//! claims the same change touched without testing anything new for them.
//! Runs the sample app with real vibecheck runs; needs python3 and git.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::let_underscore_must_use
)]
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

fn claim(ok: bool, what: &str) {
    assert!(ok, "CLAIM-FAILED: {what}");
}

fn read(path: &Path) -> Value {
    let bytes =
        std::fs::read(path).unwrap_or_else(|e| panic!("CLAIM-FAILED: {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap()
}

/// Builds the sample app and its packs under `root`.
fn build_sample(root: &Path) {
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let vibecheck = audit.with_file_name("vibecheck");
    assert!(vibecheck.exists(), "build the vibecheck binary first");
    let out = Command::new("bash")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("sample/make-sample.sh"))
        .arg(&vibecheck)
        .arg(&audit)
        .arg(root.join("pack"))
        .env("TMPDIR", root)
        .output()
        .unwrap();
    let log =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    claim(
        out.status.success(),
        &format!("the sample did not build:\n{log}"),
    );
}

#[test]
fn a_kept_claim_shown_again_is_not_old_cases_only() {
    let root = std::env::temp_dir().join(format!("vibecheck-again-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    build_sample(&root);
    let pack = root.join("pack-shown-again");
    let commits = read(&pack.join("commits.json"));
    let last = commits["commits"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["accepted"].as_array().and_then(|a| a.first()))
        .filter_map(Value::as_str)
        .next_back()
        .unwrap()
        .to_string();
    let run = commits["accepted"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["bundle"] == last.as_str())
        .unwrap_or_else(|| panic!("CLAIM-FAILED: the extending run is not accepted"));
    let old: Vec<&str> = run["old_cases_only"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    claim(
        !old.contains(&"dose-is-capped"),
        &format!("the cap claim, shown again by its edited test, is named old cases only: {old:?}"),
    );
    claim(
        old.contains(&"half-mg-rounding"),
        &format!("a kept claim the change touched without a new test is not named: {old:?}"),
    );
    let attestation = read(&pack.join("evidence").join(&last).join("attestation.json"));
    let rerun = attestation["claims"]["kept"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["id"] == "dose-is-capped")
        .map(|k| k["rerun"].clone())
        .unwrap();
    claim(
        rerun["matched_line"]
            .as_str()
            .is_some_and(|l| l.contains("ValueError not raised")),
        &format!("the edited test's run on the old code is not in the pack: {rerun}"),
    );
    let out = Command::new("python3")
        .arg("-I")
        .arg(pack.join("verify.py"))
        .arg(&pack)
        .output()
        .unwrap();
    claim(
        out.status.success(),
        &format!(
            "the pack's own checker refuses it:\n{}",
            String::from_utf8_lossy(&out.stdout)
        ),
    );
    let _ = std::fs::remove_dir_all(&root);
}
