//! Claim `a-repo-with-no-config-is-told-how-to-start` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::Path;
use std::process::Command;

fn run(root: &Path, program: &str, args: &[&str]) -> (i32, String) {
    let out = Command::new(program)
        .args(args)
        .current_dir(root.join("repo"))
        .env("HOME", root.join("home"))
        .env_remove("XDG_CONFIG_HOME")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap(), text)
}

#[test]
fn plain_vibecheck_and_verify_in_a_repo_with_no_config_say_to_run_adopt() {
    let root = std::env::temp_dir().join(format!("vibecheck-claim-fresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("repo")).unwrap();
    std::fs::write(root.join("repo/.gitignore"), ".vibecheck/\n").unwrap();
    std::fs::write(root.join("repo/a.txt"), "a\n").unwrap();
    run(&root, "git", &["init", "-q", "-b", "main", "."]);
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "first"]);
    std::fs::write(root.join("repo/b.txt"), "b\n").unwrap();
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "second"]);
    let bin = env!("CARGO_BIN_EXE_vibecheck");
    for args in [&[][..], &["verify", "--base", "HEAD~1"][..]] {
        let (code, text) = run(&root, bin, args);
        assert!(
            code == 2 && text.contains("no vibecheck.toml") && text.contains("`vibecheck adopt`"),
            "CLAIM-FAILED: vibecheck {args:?} in a repo with no vibecheck.toml did not say how to start (exit {code}):\n{text}"
        );
    }
    let _ = std::fs::remove_dir_all(&root);
}
