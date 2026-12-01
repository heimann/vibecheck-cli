//! Claim `audit-export-offline-line-pins-the-key-it-used` (claims.toml).
//! The export's "Check it offline" line, run exactly as printed, judges the
//! pack with the team server key the export pinned, so an auditor who
//! follows it counts what the export counted. Needs python3 and git.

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

/// Runs the export's "Check it offline:" line exactly as printed.
fn run_printed(said: &str) -> (String, bool, String) {
    let line = said
        .lines()
        .find_map(|l| l.strip_prefix("Check it offline: "))
        .unwrap_or_default()
        .to_string();
    let words: Vec<&str> = line.split_whitespace().collect();
    let Some((program, args)) = words.split_first() else {
        return (line, false, String::new());
    };
    let out = Command::new(program).args(args).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    (line, out.status.success(), text)
}

#[test]
fn the_printed_offline_line_pins_the_key_the_export_used() {
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let data =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../crates/vibecheck-core/testdata/receipt");
    let bundle = std::fs::read(data.join("attestation.json")).unwrap();
    let receipt = std::fs::read(data.join("receipt.json")).unwrap();
    let root = std::env::temp_dir().join(format!("vibecheck-offline-line-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = make_repo(&root, &data, &bundle, &receipt);
    let key = root.join("signing_key");
    std::fs::write(
        &key,
        encode_signing_key(&ed25519_dalek::SigningKey::from_bytes(&[7; 32])),
    )
    .unwrap();
    let ledger = std::fs::read_to_string(data.join("ledger_key.pub")).unwrap();
    let ledger = ledger
        .lines()
        .find(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .unwrap()
        .trim()
        .to_string();

    // Control: no key saved, so the line pins none.
    let bare = root.join("bare-home");
    std::fs::create_dir_all(&bare).unwrap();
    let said = export(&audit, &repo, &bare, &key, &root.join("pack-bare"));
    let (line, ok, _) = run_printed(&said);
    claim(
        ok && !line.contains("--ledger-key"),
        &format!("with no key saved, the offline line pinned one or failed:\n{line}"),
    );

    let home = root.join("home");
    std::fs::create_dir_all(home.join(".config/vibecheck")).unwrap();
    std::fs::write(
        home.join(".config/vibecheck/ledger_keys"),
        format!("{ledger}\n"),
    )
    .unwrap();
    let said = export(&audit, &repo, &home, &key, &root.join("pack"));
    let (line, ok, text) = run_printed(&said);
    let _ = std::fs::remove_dir_all(&root);
    claim(
        ok && line.contains(&format!("--ledger-key {ledger}")),
        &format!(
            "the offline line does not pin the key the export used, or fails:\n{said}\n{text}"
        ),
    );
    claim(
        !text.contains("ledger key"),
        &format!("the offline check still says ledger key:\n{text}"),
    );
}
