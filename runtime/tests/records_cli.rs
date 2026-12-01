//! Claim `thin-runtime-evidence-is-inconclusive` (claims.toml). Kept in its
//! own file, using only the built binary, so vibecheck can copy it onto the
//! old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Command;

use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::json;
use sha2::{Digest as _, Sha256};

const SAYS: &str = "A user's saved links are never shown to another user.";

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
        format!("version = 0\n\n[[claim]]\nid = \"entries-stay-private\"\nsays = \"{SAYS}\"\nrequired_strength = \"observed\"\n\n[claim.runtime]\nprobes = [\"inbox.rows\"]\nmin_observations = 100\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("runtime-keys.toml"),
        format!(
            "version = 0\napp = \"keepsake\"\n\n[[evidence_key]]\nenvironment = \"production\"\npublic_key = \"{}\"\n",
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

#[test]
fn thin_runtime_evidence_writes_an_inconclusive_record() {
    let dir = std::env::temp_dir().join(format!("vibecheck-records-cli-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let (key, commit) = repo_with_claims(&dir);
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let public = key.verifying_key();

    let payload = json!({
        "schema": "vibecheck/runtime-evidence/v0", "app": "keepsake", "environment": "production",
        "exported_at_ms": 9000, "from_ms": 0, "to_ms": 9000,
        "exporter": {"release": commit, "source_dirty": false, "boot": "ff"},
        "claims": {"entries-stay-private": SAYS},
        "observations": [{"id": 1, "claim": "entries-stay-private", "probe": "inbox.rows",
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

    let out = Command::new(env!("CARGO_BIN_EXE_vibecheck-runtime"))
        .args([
            "records", "--commit", "HEAD", "--out", "records", "app.json",
        ])
        .current_dir(&dir)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let claim_dir = dir.join("records/entries-stay-private");
    let record = std::fs::read_dir(&claim_dir)
        .ok()
        .and_then(|mut d| d.next())
        .map(|e| std::fs::read_to_string(e.unwrap().path().join("record.json")).unwrap());
    let record =
        record.unwrap_or_else(|| panic!("CLAIM-FAILED: no record for thin evidence:\n{stdout}"));
    let record: serde_json::Value = serde_json::from_str(&record).unwrap();
    assert_eq!(
        record["outcome"], "inconclusive",
        "CLAIM-FAILED: thin evidence was not inconclusive"
    );
    assert_eq!(record["body"]["observations"], 3);
    std::fs::remove_dir_all(&dir).ok();
}
