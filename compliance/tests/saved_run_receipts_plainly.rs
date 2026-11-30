//! `vibecheck submit` saves each run's ledger receipt beside its bundle in
//! `.vibecheck/out/` and does not commit it. The audit pack must still
//! carry that receipt for a run committed in the repository, and its
//! offline checker must count it; a receipt left beside a bundle that is
//! not committed adds no run. Needs python3 and git.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::let_underscore_must_use
)]
use std::path::{Path, PathBuf};
use std::process::Command;

use vibecheck_core::digest::sha256_hex;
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

#[test]
fn saved_run_receipts_are_carried() {
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let data =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/vibecheck-core/testdata/receipt");
    let bundle = std::fs::read(data.join("attestation.json")).unwrap();
    let receipt = std::fs::read(data.join("receipt.json")).unwrap();
    let root =
        std::env::temp_dir().join(format!("vibecheck-saved-receipts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = make_repo(&root, &data, &bundle, &receipt);

    let key = root.join("signing_key");
    std::fs::write(
        &key,
        encode_signing_key(&ed25519_dalek::SigningKey::from_bytes(&[7; 32])),
    )
    .unwrap();
    let ledger = std::fs::read_to_string(data.join("ledger_key.pub")).unwrap();
    let pack = root.join("pack");
    let out = Command::new(&audit)
        .args(["export", "--base", "HEAD~1", "--out"])
        .arg(&pack)
        .arg("--key")
        .arg(&key)
        .arg("--ledger-key")
        .arg(data.join("ledger_key.pub"))
        .current_dir(&repo)
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");

    let sha = sha256_hex(&bundle);
    claim(
        pack.join(format!("evidence/{sha}/receipt.json")).exists(),
        "the pack leaves out the run receipt submit saved beside a committed bundle",
    );
    claim(
        !pack
            .join(format!(
                "evidence/{}",
                sha256_hex(&std::fs::read(data.join("other.json")).unwrap())
            ))
            .exists(),
        "a bundle found only in the working copy was added to the pack",
    );
    let out = Command::new("python3")
        .arg("-I")
        .arg(pack.join("verify.py"))
        .arg(&pack)
        .args(["--ledger-key", ledger.trim()])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    claim(
        out.status.success(),
        &format!("the pack does not check out:\n{text}"),
    );
    claim(
        text.contains("1 with a valid team server receipt"),
        &format!("the pack's checker does not count the saved receipt:\n{text}"),
    );
    let _ = std::fs::remove_dir_all(&root);
}
