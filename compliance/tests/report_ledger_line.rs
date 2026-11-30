//! The report says, from the receipts the pack holds, which counted runs a
//! ledger re-ran, which it only countersigned and which it did neither for,
//! naming each run; it never says that no ledger re-runs checks. Built from
//! the sample app with real vibecheck runs and no ledger, so every counted
//! run rests on the agent's signature alone. Needs python3 and git.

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

#[test]
fn the_report_names_what_the_ledger_did_for_each_run() {
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let vibecheck = audit.with_file_name("vibecheck");
    assert!(vibecheck.exists(), "build the vibecheck binary first");
    let root = std::env::temp_dir().join(format!("vibecheck-ledger-line-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let pack = root.join("pack");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("sample/make-sample.sh");
    let out = Command::new("bash")
        .arg(&script)
        .arg(&vibecheck)
        .arg(&audit)
        .arg(&pack)
        .env("TMPDIR", &root)
        .env_remove("VIBECHECK_SAMPLE_LEDGER")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report = std::fs::read_to_string(pack.join("report.md")).unwrap();
    claim(
        !report.contains("re-runs them yet"),
        "the report still says no ledger re-runs checks",
    );
    let commits: Value =
        serde_json::from_slice(&std::fs::read(pack.join("commits.json")).unwrap()).unwrap();
    let mut counted: Vec<String> = commits["commits"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|c| c["accepted"].as_array().cloned().unwrap_or_default())
        .map(|s| s.as_str().unwrap()[..12].to_string())
        .collect();
    counted.sort();
    counted.dedup();
    assert!(!counted.is_empty(), "the sample has no counted runs");
    let want = format!(
        "Of the {} counted runs, {} ({}) no pinned ledger countersigned: they rest on the agent's signature alone.",
        counted.len(),
        counted.len(),
        counted.join(", ")
    );
    claim(
        report.contains(&want),
        &format!("the report does not say, run by run, that no ledger countersigned or re-ran them; wanted {want:?} in:\n{report}"),
    );
    let _ = std::fs::remove_dir_all(&root);
}
