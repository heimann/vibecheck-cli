//! Claim `runs-record-the-tool-versions-the-checks-ran` (claims.toml). Kept in
//! its own file so vibecheck can copy it onto the old code and see it fail
//! there.

#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

fn run(root: &Path, path: &str, program: &str, args: &[&str]) -> (i32, String) {
    let out = Command::new(program)
        .args(args)
        .current_dir(root.join("repo"))
        .env("HOME", root.join("home"))
        .env("PATH", path)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"))
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .env("NO_COLOR", "1")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

/// A real executable under a toolchain's name, so the process the check runs
/// is that file (a script would show as its shell).
fn tool(dir: &Path, name: &str, real: &str) -> String {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::copy(real, dir.join(name)).unwrap();
    dir.display().to_string()
}

fn config(checks: &[&str]) -> String {
    let mut c = "version = 0\n[env]\npass = [\"PATH\"]\n".to_string();
    for (i, run) in checks.iter().enumerate() {
        c.push_str(&format!(
            "[[check]]\nid = \"c{i}\"\nkind = \"test\"\nrun = {run:?}\nrequired = true\n"
        ));
    }
    c
}

/// vibecheck's own PATH has one `node` (really `true`) and a `python3` no
/// check runs; the check puts another `node` (really `sleep`) first on its
/// own PATH and runs it. The record must name the one the check ran and
/// leave python3 out. Then two checks run two different nodes: node is left
/// out, since no one version can be named.
#[test]
fn a_run_records_the_versions_its_checks_ran_not_vibechecks_own() {
    let root = std::env::temp_dir().join(format!("vibecheck-tools-ran-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let outer = tool(&root.join("outer"), "node", "/bin/true");
    tool(&root.join("outer"), "python3", "/bin/true");
    let own = tool(&root.join("own"), "node", "/bin/sleep");
    let other = tool(&root.join("other"), "node", "/usr/bin/timeout");
    let path = format!("{outer}:{}", std::env::var("PATH").unwrap());
    let git = |args: &[&str]| assert_eq!(run(&root, &path, "git", args).0, 0, "git {args:?}");
    let write =
        |name: &str, text: &str| std::fs::write(root.join("repo").join(name), text).unwrap();

    git(&["init", "-q", "-b", "main", "."]);
    write(".gitignore", ".vibecheck/\n");
    write("claims.toml", "version = 0\n");
    write(
        "vibecheck.toml",
        &config(&[&format!("PATH={own}:$PATH node 1")]),
    );
    git(&["add", "-A"]);
    git(&["commit", "-qm", "one node"]);
    let (code, text) = run(
        &root,
        &path,
        BIN,
        &["verify", "--nothing-to-show", "a test repo"],
    );
    assert_eq!(code, 0, "{text}");
    let (_, text) = run(&root, &path, BIN, &["HEAD", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let tools = &v["latest"]["tools"];
    assert!(
        tools["node"]
            .as_str()
            .is_some_and(|n| n.starts_with("sleep (GNU coreutils)")),
        "CLAIM-FAILED: the record does not name the node the check ran: {tools}"
    );
    assert!(
        tools.get("python3").is_none(),
        "CLAIM-FAILED: a tool no check ran was recorded: {tools}"
    );

    write(
        "vibecheck.toml",
        &config(&[
            &format!("PATH={own}:$PATH node 1"),
            &format!("PATH={other}:$PATH node --foreground 5 sleep 1"),
        ]),
    );
    git(&["commit", "-qam", "two nodes"]);
    let (code, text) = run(
        &root,
        &path,
        BIN,
        &["verify", "--nothing-to-show", "a test repo"],
    );
    assert_eq!(code, 0, "{text}");
    let (_, text) = run(&root, &path, BIN, &["HEAD", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let tools = &v["latest"]["tools"];
    assert!(
        tools.get("node").is_none(),
        "CLAIM-FAILED: checks ran two nodes, but one version was recorded: {tools}"
    );
    let _ = std::fs::remove_dir_all(&root);
}
