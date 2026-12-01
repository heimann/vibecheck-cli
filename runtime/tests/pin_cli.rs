//! Claim `pinned-keys-replace-file-keys` (claims.toml). Kept in its own file,
//! using only the built binary, so vibecheck can copy it onto the old code.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Command;

use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::json;
use sha2::{Digest as _, Sha256};

const SAYS: &str = "A user's saved links are never shown to another user.";

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(b)
}

/// claims.toml with one runtime claim, and runtime-keys.toml listing `listed`.
fn write_claims(dir: &Path, listed: &SigningKey) {
    std::fs::write(
        dir.join("claims.toml"),
        format!("version = 0\n\n[[claim]]\nid = \"entries-stay-private\"\nsays = \"{SAYS}\"\nrequired_strength = \"observed\"\n\n[claim.runtime]\nprobes = [\"inbox.rows\"]\nmin_observations = 1\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("runtime-keys.toml"),
        format!(
            "version = 0\napp = \"keepsake\"\n\n[[evidence_key]]\nenvironment = \"production\"\npublic_key = \"{}\"\n",
            b64(listed.verifying_key().as_bytes())
        ),
    )
    .unwrap();
}

/// One clean observation signed by `key`.
fn evidence(key: &SigningKey) -> String {
    let payload = json!({
        "schema": "vibecheck/runtime-evidence/v0", "app": "keepsake", "environment": "production",
        "exported_at_ms": 9000, "from_ms": 0, "to_ms": 9000,
        "exporter": {"release": "abc", "source_dirty": false, "boot": "ff"},
        "claims": {"entries-stay-private": SAYS},
        "observations": [{"id": 1, "claim": "entries-stay-private", "probe": "inbox.rows",
            "environment": "production", "release": "abc", "source_dirty": false, "boot": "ff",
            "from_ms": 1000, "to_ms": 2000, "checked": 3, "violated": 0}]
    })
    .to_string();
    let public = key.verifying_key();
    let key_id: String = Sha256::digest(public.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    json!({"payload": payload, "alg": "ed25519", "key_id": key_id,
        "public_key": b64(public.as_bytes()), "sig": b64(&key.sign(payload.as_bytes()).to_bytes())})
    .to_string()
}

fn check(dir: &Path, extra: &[&str]) -> i32 {
    Command::new(env!("CARGO_BIN_EXE_vibecheck-runtime"))
        .arg("check")
        .args(extra)
        .arg("app.json")
        .current_dir(dir)
        .output()
        .unwrap()
        .status
        .code()
        .unwrap()
}

#[test]
fn a_pinned_key_replaces_the_key_in_the_repo() {
    let dir = std::env::temp_dir().join(format!("vibecheck-pin-cli-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let registered = SigningKey::from_bytes(&[3; 32]);
    let edited_in = SigningKey::from_bytes(&[4; 32]);
    // The repo lists a key someone edited in, and the file is signed with it.
    write_claims(&dir, &edited_in);
    std::fs::write(dir.join("app.json"), evidence(&edited_in)).unwrap();
    let pin = format!("production={}", b64(registered.verifying_key().as_bytes()));
    let code = check(&dir, &["--pin", &pin]);
    assert_eq!(
        code, 1,
        "CLAIM-FAILED: with --pin, the repo's key was still trusted (exit {code})"
    );
    std::fs::write(dir.join("app.json"), evidence(&registered)).unwrap();
    let code = check(&dir, &["--pin", &pin]);
    assert_eq!(
        code, 0,
        "CLAIM-FAILED: the pinned key was not accepted (exit {code})"
    );
    std::fs::remove_dir_all(&dir).ok();
}
