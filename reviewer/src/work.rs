//! Effects the review needs beyond the core's traits, built on them: running
//! git and shell commands through `ProcessRunner`, and putting one break in
//! place and taking it out again.

use std::path::{Path, PathBuf};

use vibecheck_core::digest::sha256_hex;
use vibecheck_core::flow::{internal, Stop};
use vibecheck_core::traits::{RunOutcome, RunRequest, World};

use crate::limits::{MAX_DIFF_BYTES, MAX_SOURCE_BYTES};
use crate::mutate::Mutant;

const GIT_TIMEOUT_MS: u64 = 120_000;

/// Quotes one argument for `/bin/sh`.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// A scratch directory for command output that is not evidence.
pub struct Scratch {
    pub dir: PathBuf,
    pub next: u32,
    /// The last modification time `stamp` gave a file, in Unix seconds.
    pub stamped: u64,
}

impl Scratch {
    fn log(&mut self) -> PathBuf {
        self.next += 1;
        self.dir.join(format!("{}.out", self.next))
    }
}

/// Runs a vibecheck-owned command (git) with vibecheck's own environment and
/// returns its output; a non-zero exit is an error.
pub fn command(w: &World, s: &mut Scratch, cwd: &Path, cmd: &str) -> Result<Vec<u8>, Stop> {
    let log = s.log();
    let outcome = w
        .proc
        .run(&RunRequest {
            command: cmd.to_string(),
            cwd: cwd.to_path_buf(),
            env: Vec::new(),
            inherit_env: true,
            log_path: log.clone(),
            timeout_ms: GIT_TIMEOUT_MS,
            log_limit_bytes: MAX_DIFF_BYTES,
        })
        .map_err(internal)?;
    let out = w.fs.read(&log, MAX_DIFF_BYTES * 2).map_err(internal)?;
    if outcome.exit_code != Some(0) {
        let text = String::from_utf8_lossy(&out);
        return Err(Stop::Internal(format!("`{cmd}` failed: {}", text.trim())));
    }
    Ok(out)
}

/// What one run of a test left behind.
#[derive(Debug, Clone)]
pub struct Ran {
    pub outcome: RunOutcome,
    pub log: String,
    pub log_sha256: String,
    pub duration_ms: u64,
}

/// Runs a claim's test with the scrubbed environment, logging to `log_path`.
pub fn run_test(
    w: &World,
    cwd: &Path,
    cmd: &str,
    env: &[(String, String)],
    log_path: &Path,
    timeout_ms: u64,
) -> Result<Ran, Stop> {
    let start = w.clock.monotonic_ms();
    let outcome = w
        .proc
        .run(&RunRequest {
            command: cmd.to_string(),
            cwd: cwd.to_path_buf(),
            env: env.to_vec(),
            inherit_env: false,
            log_path: log_path.to_path_buf(),
            timeout_ms,
            log_limit_bytes: vibecheck_core::limits::MAX_LOG_BYTES,
        })
        .map_err(internal)?;
    let duration_ms = w.clock.monotonic_ms().saturating_sub(start);
    w.fs.sync(log_path).map_err(internal)?;
    let bytes =
        w.fs.read(log_path, vibecheck_core::limits::MAX_LOG_READ_BYTES)
            .map_err(internal)?;
    Ok(Ran {
        outcome,
        log_sha256: sha256_hex(&bytes),
        log: String::from_utf8_lossy(&bytes).into_owned(),
        duration_ms,
    })
}

/// A patch `git apply --unidiff-zero` reapplies, so anyone can repeat the break.
pub fn patch_text(m: &Mutant) -> String {
    format!(
        "--- a/{p}\n+++ b/{p}\n@@ -{l} +{l} @@\n-{b}\n+{a}\n",
        p = m.file,
        l = m.line,
        b = m.before,
        a = m.after
    )
}

/// Replaces line `m.line` of the worktree's file with the mutant, after
/// checking that it still reads `m.before`. Returns false when it does not.
pub fn apply(w: &World, worktree: &Path, m: &Mutant) -> Result<bool, Stop> {
    let path = worktree.join(&m.file);
    let bytes = w.fs.read(&path, MAX_SOURCE_BYTES).map_err(internal)?;
    let Ok(text) = String::from_utf8(bytes) else {
        return Ok(false);
    };
    let mut lines: Vec<&str> = text.split('\n').collect();
    let Some(index) = usize::try_from(m.line).ok().and_then(|l| l.checked_sub(1)) else {
        return Ok(false);
    };
    let Some(current) = lines.get(index).copied() else {
        return Ok(false);
    };
    let (body, cr) = match current.strip_suffix('\r') {
        Some(b) => (b, "\r"),
        None => (current, ""),
    };
    if body != m.before {
        return Ok(false);
    }
    let replaced = format!("{}{cr}", m.after);
    lines[index] = &replaced;
    w.fs.write_atomic(&path, lines.join("\n").as_bytes(), false)
        .map_err(internal)?;
    Ok(true)
}

/// Gives `file` a modification time later than any it had before. Without
/// this, a break that keeps the file's size and lands in the same second can
/// leave a build cache (Python's .pyc, Mix, make) running the previous code,
/// so a break could look noticed when the test never saw it, or the
/// reverse. Each call moves strictly forward, so the next run rebuilds.
pub fn stamp(w: &World, s: &mut Scratch, worktree: &Path, file: &str) -> Result<(), Stop> {
    let now = w.clock.now_unix_ms() / 1000;
    s.stamped = s.stamped.max(now + 2) + 2;
    let (t, q) = (s.stamped, sh_quote(file));
    command(
        w,
        s,
        worktree,
        &format!(
            "touch -d @{t} -- {q} 2>/dev/null || perl -e 'utime {t}, {t}, @ARGV or exit 1' -- {q}"
        ),
    )?;
    Ok(())
}

/// Puts the committed file back, mode included, and checks that no tracked
/// file in the worktree differs from the commit: a later run must not see an
/// earlier break, or a file the test itself changed.
pub fn restore(w: &World, s: &mut Scratch, worktree: &Path, file: &str) -> Result<(), Stop> {
    command(
        w,
        s,
        worktree,
        &format!("git checkout --quiet -- {}", sh_quote(file)),
    )?;
    stamp(w, s, worktree, file)?;
    if !w.git.status(worktree, false).map_err(internal)?.is_empty() {
        return Err(Stop::Internal(
            "a tracked file in the review worktree differs from the commit after a break was \
             taken out (the test may change tracked files); the review stops rather than judge \
             later breaks on changed code"
                .into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoting_survives_single_quotes() {
        assert_eq!(sh_quote("a'b c"), "'a'\\''b c'");
    }
}
