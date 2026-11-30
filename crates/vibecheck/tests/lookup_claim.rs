//! Claim `lookups-never-pass-edited-evidence` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.

#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

fn run(root: &Path, cwd: &Path, program: &str, args: &[&str]) -> (i32, String) {
    let out = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env("HOME", root.join("home"))
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn write(repo: &Path, path: &str, text: &str) {
    let p = repo.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn expect(what: &str, got: i32, want: i32, text: &str) {
    assert!(
        got == want,
        "CLAIM-FAILED: {what}: vibecheck exited {got}, expected {want}\n{text}"
    );
}

/// A change with a shown claim, verified; returns (root, repo, head).
fn verified() -> (PathBuf, PathBuf, String) {
    let root = std::env::temp_dir().join(format!("vibecheck-lookup-claim-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    let git = |args: &[&str]| assert_eq!(run(&root, &repo, "git", args).0, 0, "git {args:?}");
    git(&["init", "-q", "-b", "main", "."]);
    write(&repo, ".gitignore", ".vibecheck/\n");
    write(&repo, "row.html", "<span>Reading</span>\n");
    write(
        &repo,
        "vibecheck.toml",
        "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"ok\"\nkind = \"test\"\nrun = \"echo ok\"\nrequired = true\n",
    );
    write(&repo, "claims.toml", "version = 0\n");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    git(&["checkout", "-qb", "feature"]);
    write(&repo, "row.html", "<a href=\"/c/1\">Reading</a>\n");
    write(
        &repo,
        "tests/link.sh",
        "grep -q href row.html || { echo 'AssertionError: no link'; exit 1; }\n",
    );
    write(
        &repo,
        "claims.toml",
        "version = 0\n[[claim]]\nid = \"names-link\"\nsays = \"Each name links.\"\n\
         [claim.test]\nrun = \"sh tests/link.sh\"\nfiles = [\"tests/link.sh\"]\nfails_with = \"AssertionError\"\n",
    );
    git(&["add", "-A"]);
    git(&["commit", "-qm", "names link"]);
    let (_, head) = run(&root, &repo, "git", &["rev-parse", "HEAD"]);
    let head = head.trim().to_string();
    let (code, text) = run(&root, &repo, BIN, &["verify"]);
    assert_eq!(code, 0, "{text}");
    (root, repo, head)
}

#[test]
fn a_lookup_says_cant_tell_when_any_log_of_the_run_was_edited() {
    let (root, repo, head) = verified();
    let (code, text) = run(&root, &repo, BIN, &[&head]);
    expect("an untouched run", code, 0, &text);
    let dir = repo.join(".vibecheck/out").join(&head).join("logs");
    for log in [
        "ok.log",
        "claims/before/names-link.log",
        "claims/after/names-link.log",
    ] {
        let file = dir.join(log);
        let original = std::fs::read(&file).unwrap();
        std::fs::write(&file, "AssertionError: edited\n").unwrap();
        let (code, text) = run(&root, &repo, BIN, &[&head]);
        expect(&format!("after editing {log}"), code, 7, &text);
        std::fs::write(&file, original).unwrap();
    }
    let _ = std::fs::remove_dir_all(&root);
}
