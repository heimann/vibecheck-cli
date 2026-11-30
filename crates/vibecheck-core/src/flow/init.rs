//! `vibecheck init`: a starter config and a signing key.

use std::path::Path;

use crate::config::CONFIG_FILE;
use crate::flow::{ensure_signing_key, internal, read_text, stopped, Exit, Stop, EXIT_PASS};
use crate::keys::{encode_public_key, key_id, TRUSTED_KEYS_FILE};
use crate::traits::World;

/// The spec's example config, for Rust repos.
pub const RUST_STARTER: &str = r#"version = 0

[env]
pass = ["PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME"]  # everything else is scrubbed
cache_dirs = ["target"]  # shared with earlier vibecheck runs, never with your checkout

[[setup]]
run = "cargo fetch --locked"

[[check]]
id = "tests"
kind = "test"
run = "cargo test --locked"
required = true
timeout_secs = 900

[[check]]
id = "lint"
kind = "static-analysis"
run = "cargo clippy --all-targets -- -D warnings"
required = true

[[check]]
id = "audit"
kind = "security"
run = "cargo audit"
required = false
"#;

/// For other repos. Its only check fails, so an unedited starter never passes.
pub const GENERIC_STARTER: &str = r#"version = 0

[env]
pass = ["PATH", "HOME"]  # everything else is scrubbed
cache_dirs = []

# Each run starts from a clean copy of the commit, with nothing installed.
# Installs go in setup steps, which run first, such as:
#
# [[setup]]
# run = "npm ci"
# timeout_secs = 600

# One [[check]] per command this project uses to test and lint. kind is a
# label, such as test, lint or static-analysis.
[[check]]
id = "tests"
kind = "test"
run = "echo 'vibecheck: replace this check in vibecheck.toml with your test command' >&2; exit 1"
required = true
timeout_secs = 900
"#;

pub fn run(w: &World) -> Exit {
    match init(w) {
        Ok(text) => Exit {
            code: EXIT_PASS,
            stdout: text,
        },
        Err(stop) => stopped(w, &stop),
    }
}

fn init(w: &World) -> Result<String, Stop> {
    let cwd = w.fs.current_dir().map_err(internal)?;
    let repo = w.git.repo_root(&cwd).map_err(Stop::Usage)?;
    let mut out = String::new();
    let config = repo.join(CONFIG_FILE);
    if w.fs.exists(&config).map_err(internal)? {
        out.push_str(&format!("kept existing {CONFIG_FILE}\n"));
    } else {
        let starter = if w.fs.exists(&repo.join("Cargo.toml")).map_err(internal)? {
            RUST_STARTER
        } else {
            GENERIC_STARTER
        };
        w.fs.write_atomic(&config, starter.as_bytes(), false)
            .map_err(internal)?;
        out.push_str(&format!("wrote {}\n", config.display()));
    }
    out.push_str(&ignore_vibecheck_dir(w, &repo)?);
    out.push_str(&describe_key(w)?);
    Ok(out)
}

/// `.vibecheck/` must be ignored so bundles and the run log never get committed.
fn ignore_vibecheck_dir(w: &World, repo: &Path) -> Result<String, Stop> {
    if w.git
        .is_ignored(repo, &repo.join(".vibecheck/out"))
        .map_err(internal)?
    {
        return Ok(String::new());
    }
    let path = repo.join(".gitignore");
    let mut text = if w.fs.exists(&path).map_err(internal)? {
        read_text(w, &path, 1024 * 1024)?
    } else {
        String::new()
    };
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(".vibecheck/\n");
    w.fs.write_atomic(&path, text.as_bytes(), false)
        .map_err(internal)?;
    Ok("added .vibecheck/ to .gitignore (commit it)\n".into())
}

/// Creates the key if needed and prints how other machines treat it.
fn describe_key(w: &World) -> Result<String, Stop> {
    let (key, note) = ensure_signing_key(w)?;
    let public = key.verifying_key();
    Ok(format!(
        "{}signing key id {}\npublic key: {}\
         bundles carry this public key, so validate needs no setup elsewhere; to make \
         another machine accept only keys you choose, list this line in \
         ~/.config/vibecheck/{TRUSTED_KEYS_FILE} there or pass --trusted-key <file>\n",
        note.unwrap_or_default(),
        key_id(&public),
        encode_public_key(&public)
    ))
}
