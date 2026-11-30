//! Per-claim evidence records (review, simulation, runtime and test records
//! under .vibecheck/evidence/) are read with the core's checker and counted
//! by the gate's claim graph at each run's exact code. In the sample, a
//! review finds a break the rounding claim's test misses: the pack must
//! count that claim as broken and the change as not shown, its offline
//! checker must re-check the records, and a pack that leaves out a record
//! committed at the head must be refused even when re-signed by the
//! exporter. A review counts as reviewed only from two verified, differing
//! sessions: the sample's first-change review with session names the
//! reviewer wrote itself reads inconclusive, and its copy signed by two
//! sessions a sample ledger key issued holds, but only for a reader who
//! pins that key. Runs the sample app with real vibecheck runs; needs python3 and git.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::let_underscore_must_use
)]
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use vibecheck_core::bundle::canonical_bytes;
use vibecheck_core::digest::{base64_encode, sha256_hex};
use vibecheck_core::keys::{decode_signing_key, key_id, sign};

fn claim(ok: bool, what: &str) {
    assert!(ok, "CLAIM-FAILED: {what}");
}

fn read(path: &Path) -> Value {
    let bytes =
        std::fs::read(path).unwrap_or_else(|e| panic!("CLAIM-FAILED: {}: {e}", path.display()));
    serde_json::from_slice(&bytes).unwrap()
}

fn write_json(path: &Path, v: &Value) {
    let mut b = canonical_bytes(v).unwrap();
    b.push(b'\n');
    std::fs::write(path, b).unwrap();
}

/// Rebuilds the manifest over the pack's files and signs it, as the exporter would.
fn resign(pack: &Path, key_file: &Path) {
    let key = decode_signing_key(&std::fs::read_to_string(key_file).unwrap()).unwrap();
    let mut names = Vec::new();
    let mut stack = vec![pack.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                names.push(p.strip_prefix(pack).unwrap().to_str().unwrap().to_string());
            }
        }
    }
    names.retain(|n| n != "manifest.json" && n != "manifest.dsse.json");
    names.sort();
    let mut manifest = read(&pack.join("manifest.json"));
    manifest["subject"] = names
        .iter()
        .map(|n| json!({"name": n, "digest": {"sha256": sha256_hex(&std::fs::read(pack.join(n)).unwrap())}}))
        .collect();
    write_json(&pack.join("manifest.json"), &manifest);
    let payload = canonical_bytes(&manifest).unwrap();
    let t = "application/vnd.in-toto+json";
    let mut pae = format!("DSSEv1 {} {t} {} ", t.len(), payload.len()).into_bytes();
    pae.extend_from_slice(&payload);
    let env = json!({
        "payload": base64_encode(&payload),
        "payloadType": t,
        "signatures": [{"keyid": key_id(&key.verifying_key()), "sig": sign(&key, &pae)}],
    });
    write_json(&pack.join("manifest.dsse.json"), &env);
}

fn check(pack: &Path, repo: &Path, pins: &[String]) -> (bool, String) {
    let out = Command::new("python3")
        .arg("-I")
        .arg(pack.join("verify.py"))
        .arg(pack)
        .arg("--repo")
        .arg(repo)
        .args(pins.iter().flat_map(|k| ["--ledger-key", k.as_str()]))
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn review_records_are_read_and_counted() {
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let vibecheck = audit.with_file_name("vibecheck");
    assert!(vibecheck.exists(), "build the vibecheck binary first");
    let root = std::env::temp_dir().join(format!("vibecheck-records-test-{}", std::process::id()));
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
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    claim(
        out.status.success(),
        &format!(
            "the sample did not build:\n{stdout}{}",
            String::from_utf8_lossy(&out.stderr)
        ),
    );
    let app = PathBuf::from(
        stdout
            .lines()
            .find_map(|l| l.strip_prefix("sample repo kept at "))
            .unwrap(),
    );

    first_change(&root, &app);
    rounding_fix(&root.join("pack-old-cases-only"), &app);
    let _ = std::fs::remove_dir_all(&root);
}

/// The first change: its review caught every break. Only the copy with two
/// verified sessions holds; the one with self-named sessions cannot tell.
fn first_change(root: &Path, app: &Path) {
    let pack = root.join("pack-first-change");
    let best = read(&pack.join("claims.json"));
    let reviews: Vec<(bool, &Value)> = best["records"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["kind"] == "review")
        .map(|r| {
            let record = pack.join("records").join(r["record"].as_str().unwrap());
            (
                read(&record.join("record.json")).get("session").is_some(),
                r,
            )
        })
        .collect();
    claim(
        reviews
            .iter()
            .filter(|(session, _)| !session)
            .all(|(_, r)| r["outcome"] != "holds" && r["strength"] != "reviewed"),
        "a review with session names the reviewer wrote itself is counted as reviewed",
    );
    claim(
        reviews
            .iter()
            .any(|(session, r)| *session && r["outcome"] == "holds" && r["strength"] == "reviewed"),
        "the first change's review with verified sessions is not read as reviewed",
    );
    let ledger = std::fs::read_to_string(
        app.parent()
            .unwrap()
            .join("home/.config/vibecheck/sample_session_ledger.pub"),
    )
    .unwrap();
    let (ok, text) = check(&pack, app, &[ledger.trim().to_string()]);
    claim(
        ok && text.contains("per-claim evidence records re-checked"),
        &format!("the pack's checker refuses it with the sample ledger pinned:\n{text}"),
    );
    let (ok, text) = check(&pack, app, &[]);
    claim(
        !ok && text.contains("this check finds inconclusive"),
        &format!("the pack's checker calls the review reviewed with no ledger pinned:\n{text}"),
    );
    claim(
        read(&root.join("pack-first-change/controls.json"))["facts"]["behavior_claims"] == true,
        "the clean change is not shown",
    );
}

/// The rounding fix: its review found a break the test misses.
fn rounding_fix(pack: &Path, app: &Path) {
    let claims = read(&pack.join("claims.json"));
    claim(
        claims["records"].as_array().unwrap().iter().any(|r| {
            r["kind"] == "review" && r["claim"] == "half-mg-rounding" && r["outcome"] == "broken"
        }),
        "the review that found a missed break is not read as broken",
    );
    claim(
        claims["runs"].as_array().unwrap().iter().any(|r| {
            r["broken"]
                .as_array()
                .unwrap()
                .iter()
                .any(|c| c == "half-mg-rounding")
        }),
        "the claim graph does not count the rounding claim as broken",
    );
    claim(
        read(&pack.join("controls.json"))["facts"]["behavior_claims"] == false,
        "the pack counts the change as shown",
    );
    let report = std::fs::read_to_string(pack.join("report.md")).unwrap();
    claim(
        report.contains("## Each claim") && report.contains("| half-mg-rounding | broken |"),
        "the report does not show the broken claim",
    );
    let (ok, text) = check(pack, app, &[]);
    claim(
        ok && text.contains("per-claim evidence records re-checked"),
        &text,
    );

    // Leave the broken review out, and re-sign with the exporter's own key.
    let mut claims = claims;
    let review = claims["records"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["kind"] == "review" && r["outcome"] == "broken")
        .unwrap()["record"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::remove_dir_all(pack.join("records").join(&review)).unwrap();
    claims["records"]
        .as_array_mut()
        .unwrap()
        .retain(|r| r["record"] != review.as_str());
    write_json(&pack.join("claims.json"), &claims);
    resign(
        pack,
        &app.parent()
            .unwrap()
            .join("home/.config/vibecheck/signing_key"),
    );
    let (ok, text) = check(pack, app, &[]);
    claim(
        !ok && text.contains("does not list every evidence record"),
        &format!("a pack without the broken review was accepted:\n{text}"),
    );
}
