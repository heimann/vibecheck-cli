//! Records the git commit this binary was built from, for `vibecheck --version`.
//! A build from a source tree without git (a crate tarball) records none.

use std::path::Path;

fn git(args: &[&str]) -> Option<String> {
    std::process::Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
}

fn main() {
    let commit = git(&["rev-parse", "--short=12", "HEAD"]).unwrap_or_default();
    println!("cargo:rustc-env=VIBECHECK_BUILD_COMMIT={commit}");
    // Rebuild when HEAD moves, so the commit stays current. Only files that
    // exist are watched: cargo treats a missing one as changed, so every
    // build would relink target/debug/vibecheck, and a test starting it from
    // beside that build could find it missing. In a linked worktree, branch
    // refs live in the common git dir, not this worktree's own.
    if let (Some(dir), Some(common)) = (
        git(&["rev-parse", "--absolute-git-dir"]),
        git(&["rev-parse", "--path-format=absolute", "--git-common-dir"]),
    ) {
        let mut watch = vec![format!("{dir}/HEAD"), format!("{common}/packed-refs")];
        if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
            watch.push(format!("{common}/{branch}"));
        }
        for path in watch.iter().filter(|p| Path::new(p).exists()) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}
