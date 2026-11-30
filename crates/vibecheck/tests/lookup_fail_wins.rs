//! Claim `lookups-say-failed-over-a-bad-copy` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.

#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::Path;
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

fn verify(root: &Path, repo: &Path) -> (i32, String) {
    run(
        root,
        repo,
        BIN,
        &["verify", "--nothing-to-show", "a test repo"],
    )
}

/// A valid run of this code that failed, and a copy of it on another branch
/// flipped to pass without signing it again. The lookup must say FAILED
/// and still list the bad copy; with a valid pass instead it stays CAN'T TELL.
#[test]
fn a_valid_failing_run_reads_as_failed_beside_a_copy_that_fails_its_checks() {
    let root = std::env::temp_dir().join(format!("vibecheck-fail-wins-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let repo = root.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(root.join("home")).unwrap();
    let git = |args: &[&str]| assert_eq!(run(&root, &repo, "git", args).0, 0, "git {args:?}");
    git(&["init", "-q", "-b", "main", "."]);
    write(&repo, ".gitignore", ".vibecheck/\n");
    // The check reads a file outside the repo, so the same code can fail, then pass.
    let flag = root.join("pass");
    write(
        &repo,
        "vibecheck.toml",
        &format!(
            "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"ok\"\nkind = \"test\"\nrun = \"test -f {}\"\nrequired = true\n",
            flag.display()
        ),
    );
    write(&repo, "claims.toml", "version = 0\n");
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    let (_, head) = run(&root, &repo, "git", &["rev-parse", "HEAD"]);
    let head = head.trim().to_string();
    let out = repo.join(".vibecheck/out").join(&head);

    // A valid run fails and commits its proof. On a side branch, a copy of
    // it is flipped to pass without signing it again, so it fails its checks.
    let (code, text) = verify(&root, &repo);
    assert_eq!(code, 1, "{text}");
    let bundle = out.join("attestation.json");
    let signed = std::fs::read_to_string(&bundle).unwrap();
    assert!(signed.contains("\"result\":\"fail\""), "{signed}");
    git(&["checkout", "-qb", "side"]);
    std::fs::write(
        &bundle,
        signed.replace("\"result\":\"fail\"", "\"result\":\"pass\""),
    )
    .unwrap();
    git(&["commit", "-qam", "flipped copy"]);
    git(&["checkout", "-q", "main"]);

    let (code, text) = run(&root, &repo, BIN, &[&head, "--json"]);
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(
        code == 1 && v["state"] == "failed",
        "CLAIM-FAILED: a valid failing run beside a bad copy read as {} (exit {code})\n{text}",
        v["state"]
    );
    assert!(
        v["cant_tell"].as_array().is_some_and(|a| !a.is_empty()),
        "CLAIM-FAILED: the bad copy is no longer listed\n{text}"
    );
    let (code, text) = run(&root, &repo, BIN, &[&head]);
    assert!(
        code == 1 && text.contains("FAILED") && text.contains("can't tell:"),
        "CLAIM-FAILED: the lookup did not say FAILED and name the bad copy\n{text}"
    );

    // Control: when the valid run passes, the bad copy still keeps it from proven.
    std::fs::write(&flag, "").unwrap();
    let (code, text) = verify(&root, &repo);
    assert_eq!(code, 0, "{text}");
    // The pass is under the proof commit on top, which has the same code.
    let (code, text) = run(&root, &repo, BIN, &["HEAD"]);
    assert!(
        code == 7 && text.contains("CAN'T TELL"),
        "CLAIM-FAILED: a bad copy let a passing run read as proven\n{text}"
    );
    let _ = std::fs::remove_dir_all(&root);
}
