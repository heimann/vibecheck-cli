//! End to end: real vibecheck runs on the sample app, an exported pack, and
//! the offline checker. The checker must accept the honest pack and reject
//! one where a failed change is marked verified, even when the pack is
//! re-signed with the exporter's own key. Needs python3 and git.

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

fn write_json(path: &Path, v: &Value) {
    let mut b = canonical_bytes(v).unwrap();
    b.push(b'\n');
    std::fs::write(path, b).unwrap();
}

fn files(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p.strip_prefix(root).unwrap().to_str().unwrap().to_string());
            }
        }
    }
}

/// Rebuilds the manifest over the pack's files and signs it, as the exporter would.
fn resign(pack: &Path, key_file: &Path) {
    let key = decode_signing_key(&std::fs::read_to_string(key_file).unwrap()).unwrap();
    let mut names = Vec::new();
    files(pack, pack, &mut names);
    names.retain(|n| n != "manifest.json" && n != "manifest.dsse.json");
    names.sort();
    let mut manifest: Value =
        serde_json::from_slice(&std::fs::read(pack.join("manifest.json")).unwrap()).unwrap();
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

fn check(pack: &Path) -> (bool, String) {
    let out = Command::new("python3")
        .arg("-I")
        .arg(pack.join("verify.py"))
        .arg(pack)
        .output()
        .expect("python3 is needed to run the offline checker");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

#[test]
fn sample_pack_checks_out_and_inflated_claims_do_not() {
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let vibecheck = audit.with_file_name("vibecheck");
    assert!(vibecheck.exists(), "build the vibecheck binary first");
    let root = std::env::temp_dir().join(format!("vibecheck-audit-test-{}", std::process::id()));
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
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(stdout.contains("VALID: every signature"), "{stdout}");
    assert!(stdout.contains("6 of 9 commits"), "{stdout}");

    let (ok, text) = check(&pack);
    assert!(ok, "{text}");

    // Mark the failed change verified and re-sign with the real exporter key.
    let work = stdout
        .lines()
        .find_map(|l| l.strip_prefix("sample repo kept at "))
        .map(|p| PathBuf::from(p).parent().unwrap().to_path_buf())
        .unwrap();
    let commits_file = pack.join("commits.json");
    let mut commits: Value =
        serde_json::from_slice(&std::fs::read(&commits_file).unwrap()).unwrap();
    let mut changed = 0;
    for c in commits["commits"].as_array_mut().unwrap() {
        if c["status"] == "failed" {
            c["status"] = json!("verified");
            changed += 1;
        }
    }
    assert!(changed > 0);
    write_json(&commits_file, &commits);
    resign(&pack, &work.join("home/.config/vibecheck/signing_key"));
    let (ok, text) = check(&pack);
    assert!(!ok, "inflated pack was accepted:\n{text}");
    assert!(text.contains("this check finds failed"), "{text}");
    mixed_range_is_not_all_shown(&root, &work, &audit);
    let _ = std::fs::remove_dir_all(&root);
}

/// Every passing run must show its change, not just one: from the failed
/// change's record to the test-only change, every commit passes, the
/// rounding fix's run leaves the cap claim holding for its old cases only,
/// and the test-only change's run is clean.
fn mixed_range_is_not_all_shown(root: &Path, work: &Path, audit: &Path) {
    let predicate = |name: &str| -> Value {
        let m: Value =
            serde_json::from_slice(&std::fs::read(root.join(name).join("manifest.json")).unwrap())
                .unwrap();
        m["predicate"].clone()
    };
    let base = predicate("pack-old-cases-only")["base"]
        .as_str()
        .unwrap()
        .to_string();
    let head = predicate("pack-test-only")["head"]
        .as_str()
        .unwrap()
        .to_string();
    let mixed = root.join("pack-mixed");
    let key = work.join("home/.config/vibecheck/signing_key.pub");
    let session_ledger = work.join("home/.config/vibecheck/sample_session_ledger.pub");
    let out = Command::new(audit)
        .args(["export", "--base", &base, "--head", &head, "--out"])
        .arg(&mixed)
        .arg("--trusted-key")
        .arg(&key)
        .arg("--ledger-key")
        .arg(&session_ledger)
        .current_dir(work.join("app"))
        .env("HOME", work.join("home"))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let read = |f: &str| -> Value {
        serde_json::from_slice(&std::fs::read(mixed.join(f)).unwrap()).unwrap()
    };
    let commits = read("commits.json");
    assert!(
        commits["commits"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["status"] == "verified"),
        "every change in this range should pass: {commits}"
    );
    let runs = read("claims.json")["runs"].clone();
    let clean = |r: &Value| {
        r["still_old_cases_only"]
            .as_array()
            .is_some_and(Vec::is_empty)
            && r["broken"].as_array().is_some_and(Vec::is_empty)
    };
    let runs = runs.as_array().unwrap();
    assert!(
        runs.iter().any(clean) && !runs.iter().all(clean),
        "the range should hold a clean run and one that is not: {runs:?}"
    );
    assert!(
        read("controls.json")["facts"]["behavior_claims"] == false,
        "a pack says every passing run shows its change when one does not"
    );
    let (ok, text) = check(&mixed);
    assert!(ok, "{text}");
}
