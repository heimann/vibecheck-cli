//! On a machine that never ran `vibecheck init`, the export says what the
//! missing key is for and how to make one, not only that a file is missing.
//! Needs git.

#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::PathBuf;
use std::process::Command;

fn claim(ok: bool, what: &str) {
    assert!(ok, "CLAIM-FAILED: {what}");
}

#[test]
fn a_missing_signing_key_says_to_run_init() {
    let root = std::env::temp_dir().join(format!("vibecheck-no-key-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (app, home) = (root.join("app"), root.join("home"));
    std::fs::create_dir_all(&app).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(&app)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {out:?}");
    };
    git(&["init", "-q"]);
    std::fs::write(app.join("a"), "a\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "base"]);
    git(&["commit", "-q", "--allow-empty", "-m", "change"]);
    let out = Command::new(PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit")))
        .args(["export", "--base", "HEAD~1", "--out"])
        .arg(root.join("pack"))
        .current_dir(&app)
        .env("HOME", &home)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stderr).into_owned();
    claim(!out.status.success(), "the export went ahead without a key");
    claim(
        text.contains("signed with this machine's vibecheck key")
            && text.contains("vibecheck init"),
        &format!(
            "the error does not say what the key is for or that vibecheck init makes one:\n{text}"
        ),
    );
    claim(
        !root.join("pack").exists(),
        "a pack was written without a key",
    );
    let _ = std::fs::remove_dir_all(&root);
}
