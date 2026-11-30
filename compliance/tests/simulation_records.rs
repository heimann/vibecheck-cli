//! Simulation records are re-checked offline: an audit pack whose claim is
//! shown broadly by a simulation passes the pack's own verify.py, which
//! rebuilds the record's numbers from its log and, with a clone of the repo,
//! confirms the run replayed and passed every case the claim keeps. A record
//! whose run skipped a kept case is refused, even when the producer re-signs
//! it and the exporter re-signs the pack. Runs the sample app with real
//! vibecheck and vibecheck-sim runs; needs python3 and git.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::let_underscore_must_use
)]
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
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

fn canonical_file(v: &Value) -> Vec<u8> {
    let mut b = canonical_bytes(v).unwrap();
    b.push(b'\n');
    b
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
    std::fs::write(pack.join("manifest.json"), canonical_file(&manifest)).unwrap();
    let payload = canonical_bytes(&manifest).unwrap();
    let t = "application/vnd.in-toto+json";
    let mut pae = format!("DSSEv1 {} {t} {} ", t.len(), payload.len()).into_bytes();
    pae.extend_from_slice(&payload);
    let env = json!({
        "payload": base64_encode(&payload),
        "payloadType": t,
        "signatures": [{"keyid": key_id(&key.verifying_key()), "sig": sign(&key, &pae)}],
    });
    std::fs::write(pack.join("manifest.dsse.json"), canonical_file(&env)).unwrap();
}

fn check(pack: &Path, repo: &Path) -> (bool, String) {
    let out = Command::new("python3")
        .arg("-I")
        .arg(pack.join("verify.py"))
        .arg(pack)
        .arg("--repo")
        .arg(repo)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn simulation_records_are_rechecked_offline() {
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let vibecheck = audit.with_file_name("vibecheck");
    assert!(vibecheck.exists(), "build the vibecheck binary first");
    let root =
        std::env::temp_dir().join(format!("vibecheck-sim-records-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let vibecheck = with_sim(&root, &vibecheck);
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
    let pack = root.join("pack-simulation");
    let (ok, text) = check(&pack, &app);
    claim(
        ok && text.contains("replayed and passed the 1 saved cases"),
        &text,
    );
    claim(
        read(&pack.join("controls.json"))["facts"]["behavior_claims"] == true,
        "the simulation change is not shown",
    );
    skip_the_kept_case(&pack, &app);
    let (ok, text) = check(&pack, &app);
    claim(
        !ok && text.contains("did not replay and pass kept case"),
        &format!("a run that skipped its kept case was accepted:\n{text}"),
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// `cargo test` does not build vibecheck-sim, so build it here, in its own
/// target directory (the running `cargo test` holds the shared one's lock),
/// and put it beside a copy of vibecheck, where the sample looks for it.
fn with_sim(root: &Path, vibecheck: &Path) -> PathBuf {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let target = workspace.join("target/compliance-sim");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args([
            "build",
            "-p",
            "vibecheck-sim",
            "--features",
            "host",
            "--locked",
            "--bin",
            "vibecheck-sim",
        ])
        .arg("--target-dir")
        .arg(&target)
        .current_dir(workspace)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "building vibecheck-sim: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bin = root.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::copy(
        target.join("debug/vibecheck-sim"),
        bin.join("vibecheck-sim"),
    )
    .unwrap();
    std::fs::copy(vibecheck, bin.join("vibecheck")).unwrap();
    bin.join("vibecheck")
}

/// Drops the kept case's replay from the simulation record's log, fixes the
/// record's numbers to match, and re-signs the record with the producer's own
/// key and the pack with the exporter's.
fn skip_the_kept_case(pack: &Path, app: &Path) {
    let key_file = app
        .parent()
        .unwrap()
        .join("home/.config/vibecheck/signing_key");
    let key = decode_signing_key(&std::fs::read_to_string(&key_file).unwrap()).unwrap();
    let mut claims = read(&pack.join("claims.json"));
    let entry = claims["records"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["kind"] == "simulation")
        .unwrap();
    let old = entry["record"].as_str().unwrap().to_string();
    let dir = pack.join("records").join(&old);
    let mut record = read(&dir.join("record.json"));
    let log_path = record["body"]["after"]["log_path"]
        .as_str()
        .unwrap()
        .to_string();
    let log = std::fs::read_to_string(dir.join(&log_path)).unwrap();
    let kept: String = log
        .lines()
        .filter(|l| !l.contains("\"t\": \"regression\""))
        .map(|l| format!("{l}\n"))
        .collect();
    std::fs::write(dir.join(&log_path), &kept).unwrap();
    let digest = sha256_hex(kept.as_bytes());
    record["body"]["after"]["log_sha256"] = json!(digest);
    record["body"]["report"]["regressions_replayed"] = json!(0);
    for l in record["logs"].as_array_mut().unwrap() {
        if l["path"] == log_path.as_str() {
            l["sha256"] = json!(digest);
        }
    }
    record["signature"]["sig"] = json!(sign(&key, &signing_bytes(&record).unwrap()));
    let bytes = canonical_file(&record);
    let new = sha256_hex(&bytes);
    std::fs::write(dir.join("record.json"), &bytes).unwrap();
    std::fs::rename(&dir, pack.join("records").join(&new)).unwrap();
    entry["record"] = json!(new);
    std::fs::write(pack.join("claims.json"), canonical_file(&claims)).unwrap();
    resign(pack, &key_file);
}
