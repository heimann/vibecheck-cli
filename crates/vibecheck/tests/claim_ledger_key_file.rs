//! Claim `ledger-key-files-read-one-way` (claims.toml). Kept in its own file
//! so vibecheck can copy it onto the old code and see it fail there.

#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");
/// Two valid Ed25519 public keys: the bytes 0..32, and the curve's base point.
const KEY_A: &str = "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8=";
const KEY_B: &str = "WGZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY=";

fn run(root: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(BIN)
        .args(args)
        .current_dir(root.join("repo"))
        .env("HOME", root.join("home"))
        .env("NO_COLOR", "1")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), text)
}

/// `claims` and `gate` read a --ledger-key file as the shared ledger_keys
/// file is read: one key per line, blank and `#` lines skipped. Anything else
/// fails, naming the file and the line, and a file with no key fails too.
#[test]
fn ledger_key_files_skip_comments_and_name_what_is_wrong() {
    let root = std::env::temp_dir().join(format!("vibecheck-key-file-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let git = |args: &[&str]| {
        let ok = Command::new("git")
            .args(args)
            .current_dir(root.join("repo"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", root.join("gitconfig"))
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    };
    git(&["init", "-q", "-b", "main", "."]);
    std::fs::write(root.join("repo/claims.toml"), "version = 0\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);

    let file = |name: &str, text: &str| {
        let p = root.join(name);
        std::fs::write(&p, text).unwrap();
        p.display().to_string()
    };
    let good = file(
        "good",
        &format!("# the team's ledgers\n\n{KEY_A}\n  {KEY_B}  \n"),
    );
    let (code, text) = run(
        &root,
        &[
            "gate",
            "--require",
            "countersigned",
            "--ledger-key",
            &good,
            "--json",
        ],
    );
    assert!(
        text.contains("\"schema\"") && code != 2,
        "CLAIM-FAILED: a key file with comment and blank lines was refused (exit {code})\n{text}"
    );

    let bad = file("bad", &format!("{KEY_A}\n# fine\n{KEY_B} # ledger b\n"));
    let (code, text) = run(&root, &["claims", "--ledger-key", &bad]);
    assert!(
        code == 2 && text.contains(&bad) && text.contains("line 3"),
        "CLAIM-FAILED: a bad line did not fail naming the file and line (exit {code})\n{text}"
    );

    let empty = file("empty", "# nothing pinned yet\n");
    let (code, text) = run(&root, &["claims", "--ledger-key", &empty]);
    assert!(
        code == 2 && text.contains("holds no ledger key"),
        "CLAIM-FAILED: a key file with no key was accepted (exit {code})\n{text}"
    );
    let _ = std::fs::remove_dir_all(&root);
}
