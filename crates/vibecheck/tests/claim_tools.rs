//! Claim `runs-record-tool-versions` (claims.toml). Kept in its own file so
//! vibecheck can copy it onto the old code and see it fail there.

#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

fn run(root: &Path, cwd: &Path, path: &str, program: &str, args: &[&str]) -> (i32, String) {
    let out = Command::new(program)
        .args(args)
        .current_dir(cwd)
        .env("HOME", root.join("home"))
        .env("PATH", path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"))
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .env("NO_COLOR", "1")
        .env("SECRET_NOT_PASSED", "leaked")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn stub(dir: &Path, name: &str, body: &str) {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Stand-in toolchains first on PATH: one that answers, one that answers
/// from where and with what environment it was asked, and one that says
/// nothing. The run must record the first two as they answered, and leave
/// the silent one out.
#[test]
fn a_run_records_the_versions_the_checks_path_gives() {
    let root = std::env::temp_dir().join(format!("vibecheck-tools-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (repo, bin) = (root.join("repo"), root.join("bin"));
    for d in [&repo, &bin, &root.join("home")] {
        std::fs::create_dir_all(d).unwrap();
    }
    stub(&bin, "node", "echo v99.1.2");
    stub(
        &bin,
        "go",
        "echo \"go version go9.9 in $(basename \"$(dirname \"$PWD\")\") ${SECRET_NOT_PASSED:-scrubbed}\"",
    );
    stub(&bin, "rustc", "exit 0");
    let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
    let git =
        |args: &[&str]| assert_eq!(run(&root, &repo, &path, "git", args).0, 0, "git {args:?}");
    git(&["init", "-q", "-b", "main", "."]);
    std::fs::write(repo.join(".gitignore"), ".vibecheck/\n").unwrap();
    std::fs::write(
        repo.join("vibecheck.toml"),
        "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"ok\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n",
    )
    .unwrap();
    std::fs::write(repo.join("claims.toml"), "version = 0\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    let (code, text) = run(
        &root,
        &repo,
        &path,
        BIN,
        &["verify", "--nothing-to-show", "a test repo"],
    );
    assert_eq!(code, 0, "{text}");

    let (_, text) = run(&root, &repo, &path, BIN, &["HEAD", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let tools = &v["latest"]["tools"];
    assert!(
        tools["node"] == "v99.1.2",
        "CLAIM-FAILED: the run did not record node's version: {tools}"
    );
    assert!(
        tools["go"] == "go version go9.9 in worktrees scrubbed",
        "CLAIM-FAILED: go was not asked in the worktree with the checks' environment: {tools}"
    );
    assert!(
        tools.get("rustc").is_none(),
        "CLAIM-FAILED: a tool that gave no version was recorded: {tools}"
    );
    let (_, text) = run(&root, &repo, &path, BIN, &["HEAD"]);
    assert!(
        text.contains("node v99.1.2") && text.contains("go version go9.9"),
        "CLAIM-FAILED: the lookup does not show the recorded versions\n{text}"
    );
    let _ = std::fs::remove_dir_all(&root);
}
