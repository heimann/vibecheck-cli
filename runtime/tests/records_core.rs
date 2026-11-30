//! Claim `runtime-records-pass-core-checker` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::json;
use sha2::{Digest as _, Sha256};
use vibecheck_core::evidence::{check, RawRecord};

const SAYS: &str = "A user's records are never shown to another user.";

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

/// A git repo whose commit defines the claim and lists the production key.
fn repo_with_claims(dir: &Path) -> (SigningKey, String) {
    let key = SigningKey::from_bytes(&[2; 32]);
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let public = key.verifying_key();
    std::fs::write(
        dir.join("claims.toml"),
        format!("version = 0\n\n[[claim]]\nid = \"entries-stay-private\"\nsays = \"{SAYS}\"\nrequired_strength = \"observed\"\n\n[claim.runtime]\nprobes = [\"rows\"]\nmin_observations = 2\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("runtime-keys.toml"),
        format!(
            "version = 0\napp = \"demo\"\n\n[[evidence_key]]\nenvironment = \"production\"\npublic_key = \"{}\"\n",
            b64(public.as_bytes())
        ),
    )
    .unwrap();
    git(dir, &["init", "-q"]);
    git(dir, &["add", "."]);
    git(
        dir,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "claims",
        ],
    );
    (key, git(dir, &["rev-parse", "HEAD"]))
}

/// The app's signed counts at `commit`: three checks, none failed.
fn write_app_evidence(dir: &Path, key: &SigningKey, commit: &str) {
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let public = key.verifying_key();
    let payload = json!({
        "schema": "vibecheck/runtime-evidence/v0", "app": "demo", "environment": "production",
        "exported_at_ms": 9000, "from_ms": 0, "to_ms": 9000,
        "exporter": {"release": commit, "source_dirty": false, "boot": "ff"},
        "claims": {"entries-stay-private": SAYS},
        "observations": [{"id": 1, "claim": "entries-stay-private", "probe": "rows",
            "environment": "production", "release": commit, "source_dirty": false, "boot": "ff",
            "from_ms": 1000, "to_ms": 2000, "checked": 3, "violated": 0}]
    })
    .to_string();
    let key_id: String = Sha256::digest(public.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let file = json!({"payload": payload, "alg": "ed25519", "key_id": key_id,
        "public_key": b64(public.as_bytes()), "sig": b64(&key.sign(payload.as_bytes()).to_bytes())});
    std::fs::write(dir.join("app.json"), file.to_string()).unwrap();
}

#[test]
fn records_are_signed_so_the_core_checker_accepts_them() {
    let dir = std::env::temp_dir().join(format!("vibecheck-records-core-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(dir.join("config/vibecheck")).unwrap();
    let (key, commit) = repo_with_claims(&dir);
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let machine = SigningKey::from_bytes(&[9; 32]);
    std::fs::write(
        dir.join("config/vibecheck/signing_key"),
        format!("{}\n", b64(machine.as_bytes())),
    )
    .unwrap();
    write_app_evidence(&dir, &key, &commit);

    let out = Command::new(env!("CARGO_BIN_EXE_vibecheck-runtime"))
        .args([
            "records", "--commit", "HEAD", "--out", "records", "app.json",
        ])
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .current_dir(&dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let record_dir = std::fs::read_dir(dir.join("records/entries-stay-private"))
        .ok()
        .and_then(|mut d| d.next())
        .map(|e| e.unwrap().path())
        .unwrap_or_else(|| panic!("CLAIM-FAILED: no record written:\n{stdout}{stderr}"));
    let bytes = std::fs::read(record_dir.join("record.json")).unwrap();
    let mut logs = BTreeMap::new();
    for e in std::fs::read_dir(record_dir.join("logs")).unwrap() {
        let p = e.unwrap().path();
        let name = format!("logs/{}", p.file_name().unwrap().to_string_lossy());
        logs.insert(name, std::fs::read(&p).unwrap());
    }
    let raw = RawRecord {
        origin: "test".into(),
        bytes: bytes.clone(),
        logs,
        receipt: None,
    };
    let valid = check(&raw, &[])
        .unwrap_or_else(|e| panic!("CLAIM-FAILED: the core's checker refused the record: {e}"));
    assert_eq!(
        valid.outcome.as_str(),
        "holds",
        "CLAIM-FAILED: the record does not hold"
    );
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        v["signature"]["public_key"],
        b64(machine.verifying_key().as_bytes()),
        "CLAIM-FAILED: the record is not signed by this machine's vibecheck key"
    );
    assert_eq!(
        record_dir.file_name().unwrap().to_string_lossy(),
        valid.record_sha256,
        "CLAIM-FAILED: the record's directory is not named by its signed bytes"
    );
    std::fs::remove_dir_all(&dir).ok();
}
