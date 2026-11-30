//! Claim `version-names-the-release-and-commit` (claims.toml).
#![allow(clippy::unwrap_used)]

#[test]
fn version_prints_the_version_and_the_commit_it_was_built_from() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_vibecheck"))
        .arg("--version")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short=12", "HEAD"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let want = format!("vibecheck {}", env!("CARGO_PKG_VERSION"));
    assert!(
        out.status.success()
            && text.starts_with(&want)
            && commit.as_deref().is_none_or(|c| text.contains(c)),
        "CLAIM-FAILED: --version printed {text:?} (exit {:?}), wanted {want:?} built from {commit:?}",
        out.status.code()
    );
}
