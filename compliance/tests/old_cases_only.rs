//! A kept claim whose code the change touched holds for its old cases only
//! (contract 7). The audit pack must name it and must not count the change
//! as shown, even when every change in the range passed and its new claim
//! was shown. Runs the sample app with real vibecheck runs; needs python3 and git.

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

#[test]
fn old_cases_only_is_not_shown() {
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let vibecheck = audit.with_file_name("vibecheck");
    assert!(vibecheck.exists(), "build the vibecheck binary first");
    let root = std::env::temp_dir().join(format!("vibecheck-oco-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let out = Command::new("bash")
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("sample/make-sample.sh"))
        .arg(&vibecheck)
        .arg(&audit)
        .arg(root.join("pack"))
        .env("TMPDIR", &root)
        .output()
        .unwrap();
    let log =
        String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    claim(
        out.status.success(),
        &format!("the sample did not build:\n{log}"),
    );

    let pack = root.join("pack-old-cases-only");
    let commits = read(&pack.join("commits.json"));
    let old: Vec<&Value> = commits["accepted"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["old_cases_only"].as_array())
        .flatten()
        .collect();
    claim(
        old.iter().any(|v| *v == "dose-is-capped"),
        "the pack does not name the kept cap claim as old cases only",
    );
    claim(
        commits["commits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["status"] == "verified"),
        "every change in this range should pass, so only the old-cases-only rule can stop it",
    );
    let controls = read(&pack.join("controls.json"));
    claim(
        controls["facts"]["behavior_claims"] == false,
        "the pack counts the change as shown",
    );
    let report = std::fs::read_to_string(pack.join("report.md")).unwrap();
    claim(
        report.contains("old cases only"),
        "the report does not say why",
    );

    let check = Command::new("python3")
        .arg("-I")
        .arg(pack.join("verify.py"))
        .arg(&pack)
        .output()
        .unwrap();
    claim(
        check.status.success(),
        &String::from_utf8_lossy(&check.stdout),
    );
    let _ = std::fs::remove_dir_all(&root);
}
