//! Records `vibecheck evidence retire` moved to `.vibecheck/retired/` are
//! read by the gate's rule. The retired review that says the rounding claim
//! is broken still counts as broken; the retired test record counts for
//! nothing; each is listed with its reason. A record that does not check out
//! but says it was made for an earlier wording of the claim does not keep
//! the run from counting. The pack's own checker agrees.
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

/// The retired broken review still counts, with its reason; the retired
/// holding test record does not.
fn retired_records_count_by_the_rule(records: &[Value]) {
    let retired: Vec<&Value> = records
        .iter()
        .filter(|r| {
            r["found_at"]
                .as_str()
                .unwrap()
                .starts_with(".vibecheck/retired/half-mg-rounding/")
        })
        .collect();
    let broken = retired
        .iter()
        .find(|r| r["kind"] == "review")
        .unwrap_or_else(|| panic!("CLAIM-FAILED: the retired review is not listed: {records:?}"));
    claim(
        broken["outcome"] == "broken"
            && broken["counts_for_claim"] == true
            && broken["retired"]["reason"] == "the break it found was in code since removed",
        &format!("the retired broken review does not still count, with its reason: {broken}"),
    );
    let held = retired
        .iter()
        .find(|r| r["kind"] == "test")
        .unwrap_or_else(|| panic!("CLAIM-FAILED: the retired test record is not listed"));
    claim(
        held["outcome"] == "holds" && held["counts_for_claim"] == false,
        &format!("the retired holding test record still counts: {held}"),
    );
}

#[test]
fn retired_records_are_read_by_the_gates_rule() {
    let root = std::env::temp_dir().join(format!("vibecheck-retired-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    build_sample(&root);

    let pack = root.join("pack-retired");
    let doc = read(&pack.join("claims.json"));
    let records = doc["records"].as_array().unwrap();
    retired_records_count_by_the_rule(records);
    let run = doc["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| {
            r["claims"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c["id"] == "half-mg-rounding")
        })
        .unwrap();
    let rounding = run["claims"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "half-mg-rounding")
        .unwrap();
    claim(
        rounding["state"] == "broken",
        &format!("retiring the broken review cleared the claim: {rounding}"),
    );
    let earlier = records
        .iter()
        .find(|r| {
            r["counted"] == false
                && r["found_at"]
                    .as_str()
                    .unwrap()
                    .starts_with(".vibecheck/evidence/half-mg-rounding/")
        })
        .unwrap_or_else(|| panic!("CLAIM-FAILED: the earlier wording's record is not listed"));
    claim(
        earlier["unchecked_record"].is_string()
            && run["blocking_unchecked_records"]
                .as_array()
                .is_some_and(|b| b.is_empty()),
        &format!(
            "the record for an earlier wording keeps the run from counting: {earlier} {}",
            run["blocking_unchecked_records"]
        ),
    );
    let report = std::fs::read_to_string(pack.join("report.md")).unwrap();
    claim(
        report.contains("that says broken was retired (\"the break it found was in code since removed\"); it still counts as broken"),
        "the report does not list the retirement loudly with its reason",
    );
    let out = Command::new("python3")
        .arg("-I")
        .arg(pack.join("verify.py"))
        .arg(&pack)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    claim(
        out.status.success() && text.contains("2 retired records: 1 say broken and still count"),
        &format!("the pack's own checker does not read the retired records:\n{text}"),
    );
    let _ = std::fs::remove_dir_all(&root);
}
