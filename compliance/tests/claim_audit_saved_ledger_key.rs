//! Claim `audit-export-pins-the-team-server-key-login-saved` (claims.toml).
//! With no --ledger-key, `vibecheck-audit export` pins the team server key
//! that `vibecheck login` saved, as `vibecheck gate` does, so a pack counts
//! the team server's receipts without the flag. Needs python3 and git.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::let_underscore_must_use
)]
use std::path::{Path, PathBuf};
use std::process::Command;

use vibecheck_core::keys::encode_signing_key;

fn claim(ok: bool, what: &str) {
    assert!(ok, "CLAIM-FAILED: {what}");
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

/// A repo with one committed run, whose receipt is saved but not committed,
/// and a second bundle and receipt that are only in the working copy.
fn make_repo(root: &Path, data: &Path, bundle: &[u8], receipt: &[u8]) -> PathBuf {
    let repo = root.join("repo");
    let run = repo.join(".vibecheck/out/run");
    std::fs::create_dir_all(run.join("logs")).unwrap();
    std::fs::write(run.join("attestation.json"), bundle).unwrap();
    std::fs::write(run.join("logs/hello.log"), "hello\n").unwrap();
    std::fs::write(repo.join("a"), "a\n").unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "base"]);
    std::fs::write(repo.join("a"), "b\n").unwrap();
    git(&repo, &["commit", "-qam", "change"]);
    // Saved by submit, never committed.
    std::fs::write(run.join("receipt.json"), receipt).unwrap();
    // A bundle and receipt that are only in the working copy add no run.
    let loose = repo.join(".vibecheck/out/loose");
    std::fs::create_dir_all(&loose).unwrap();
    std::fs::copy(data.join("other.json"), loose.join("attestation.json")).unwrap();
    std::fs::write(loose.join("receipt.json"), receipt).unwrap();
    repo
}

/// Exports with HOME at `home`, and no --ledger-key; returns its output.
fn export(audit: &Path, repo: &Path, home: &Path, key: &Path, pack: &Path) -> String {
    let out = Command::new(audit)
        .args(["export", "--base", "HEAD~1", "--out"])
        .arg(pack)
        .arg("--key")
        .arg(key)
        .env("HOME", home)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The team server keys the pack says it pinned, and whether its offline
/// checker says it checks out.
fn pinned(pack: &Path) -> (usize, bool) {
    let summary: serde_json::Value =
        serde_json::from_slice(&std::fs::read(pack.join("summary.json")).unwrap()).unwrap();
    let ok = Command::new("python3")
        .arg("-I")
        .arg(pack.join("verify.py"))
        .arg(pack)
        .output()
        .unwrap()
        .status
        .success();
    (summary["ledger_key_ids"].as_array().map_or(0, Vec::len), ok)
}

#[test]
fn export_pins_the_saved_team_server_key() {
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let data =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/vibecheck-core/testdata/receipt");
    let bundle = std::fs::read(data.join("attestation.json")).unwrap();
    let receipt = std::fs::read(data.join("receipt.json")).unwrap();
    let root =
        std::env::temp_dir().join(format!("vibecheck-saved-ledger-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = make_repo(&root, &data, &bundle, &receipt);
    let key = root.join("signing_key");
    std::fs::write(
        &key,
        encode_signing_key(&ed25519_dalek::SigningKey::from_bytes(&[7; 32])),
    )
    .unwrap();
    let ledger = std::fs::read_to_string(data.join("ledger_key.pub")).unwrap();

    // Control: signed out, no key saved, nothing pinned.
    let bare = root.join("bare-home");
    std::fs::create_dir_all(&bare).unwrap();
    let pack = root.join("pack-bare");
    let said = export(&audit, &repo, &bare, &key, &pack);
    assert!(
        !said.contains("Pinned the team server key") && pinned(&pack) == (0, true),
        "with no key saved, the pack pinned a team server key:\n{said}"
    );

    // The key login saves, at the path it saves it to.
    let home = root.join("home");
    std::fs::create_dir_all(home.join(".config/vibecheck")).unwrap();
    std::fs::write(home.join(".config/vibecheck/ledger_keys"), &ledger).unwrap();
    let pack = root.join("pack");
    let said = export(&audit, &repo, &home, &key, &pack);
    let (keys, ok) = pinned(&pack);
    let _ = std::fs::remove_dir_all(&root);
    claim(
        said.contains("Pinned the team server key that vibecheck login saved"),
        &format!("export does not say it pinned the saved team server key:\n{said}"),
    );
    claim(
        keys == 1 && ok,
        &format!("the pack does not pin the saved team server key ({keys} pinned, checks out: {ok}):\n{said}"),
    );
}
