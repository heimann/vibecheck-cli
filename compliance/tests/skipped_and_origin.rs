//! Two newer kinds of run are read and re-checked offline. A check skipped
//! because none of its files changed counts for nothing, and the pack says
//! so. A change that edits only a kept claim's test runs it on the code from
//! before the claim existed (the rerun's origin); when it fails there, the
//! claim is shown again. The pack's own checker must accept both, which
//! today's checker refuses as unknown fields.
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
fn skipped_checks_and_origin_reruns_are_rechecked() {
    let root =
        std::env::temp_dir().join(format!("vibecheck-skip-origin-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    build_sample(&root);
    let pack = root.join("pack-test-only");
    let commits = read(&pack.join("commits.json"));
    let runs: Vec<Value> = commits["accepted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| {
            let sha = a["bundle"].as_str().unwrap();
            read(&pack.join("evidence").join(sha).join("attestation.json"))
        })
        .collect();
    let run = runs
        .iter()
        .find(|b| b["skipped"].as_array().is_some_and(|s| !s.is_empty()))
        .unwrap_or_else(|| panic!("CLAIM-FAILED: no run in the pack skipped a check"));
    claim(
        run["skipped"][0]["id"] == "docs"
            && run["checks"]
                .as_array()
                .unwrap()
                .iter()
                .all(|c| c["id"] != "docs"),
        &format!(
            "the skipped docs check is not recorded as skipped: {}",
            run["skipped"]
        ),
    );
    let cap = run["claims"]["kept"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["id"] == "dose-is-capped")
        .unwrap();
    claim(
        cap["rerun"]["origin"]["commit"].is_string()
            && cap["rerun"]["matched_line"]
                .as_str()
                .is_some_and(|l| l.contains("cannot import name")),
        &format!(
            "the edited cap test did not run on its origin: {}",
            cap["rerun"]
        ),
    );
    let report = std::fs::read_to_string(pack.join("report.md")).unwrap();
    claim(
        report.contains("did not run because none of the files they list changed: docs"),
        "the report does not say the docs check was skipped",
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
