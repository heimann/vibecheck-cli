//! Claim `screens-are-plain-text` (claims.toml). Runs the real binary in a
//! terminal (python3's pty), since a pipe always got plain text.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::Path;
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

fn run(dir: &Path, home: &Path, program: &str, args: &[&str], tty: bool) -> String {
    let mut c = if tty {
        let mut c = Command::new("python3");
        c.args(["-c", "import pty, sys; pty.spawn(sys.argv[1:])", program]);
        c
    } else {
        Command::new(program)
    };
    let out = c
        .args(args)
        .current_dir(dir)
        .env("HOME", home)
        .env("TERM", "xterm-256color")
        .env("COLORTERM", "truecolor")
        .env_remove("NO_COLOR")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// The text without colour codes or the terminal's carriage returns.
fn words(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

#[test]
fn a_run_and_its_lookup_on_a_terminal_are_plain_text() {
    let root = std::env::temp_dir().join(format!("vibecheck-plain-screens-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (dir, home) = (root.join("repo"), root.join("home"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let git = |args: &[&str]| run(&dir, &home, "git", args, false);
    git(&["init", "-q", "-b", "main", "."]);
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(&["add", "-A"]);
    git(&["commit", "-qm", "init"]);
    let config = "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"ok\"\n\
                  kind = \"test\"\nrun = \"echo ok\"\nrequired = true\n";
    std::fs::write(dir.join("vibecheck.toml"), config).unwrap();
    run(&dir, &home, BIN, &["init"], false);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "add vibecheck"]);
    let ran = words(&run(
        &dir,
        &home,
        BIN,
        &["--base", "HEAD~1", "--nothing-to-show", "adds vibecheck"],
        true,
    ));
    let looked = words(&run(&dir, &home, BIN, &[], true));
    let _ = std::fs::remove_dir_all(&root);
    let plain = |t: &str| {
        !t.contains("+-[")
            && !t.lines().any(|l| l.starts_with('|') && l.ends_with('|'))
            && !t.contains("LOADING")
            && !t.contains("****")
            && !t.contains("READY")
    };
    assert!(
        ran.contains("PASSED") && looked.contains("PASSED") && plain(&ran) && plain(&looked),
        "CLAIM-FAILED: on a terminal, vibecheck printed a banner, a box or READY:\n\
         --- run ---\n{ran}\n--- lookup ---\n{looked}"
    );
}
