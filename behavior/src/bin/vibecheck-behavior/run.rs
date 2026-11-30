//! The real machine: git, clean copies, and running commands with a scrubbed
//! environment, a timeout, and bounded output.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::limits;
use vibecheck_core::keys::{decode_signing_key, SIGNING_KEY_FILE};

pub fn git(repo: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("git {} printed non-UTF-8", args.join(" ")))
}

pub fn git_bytes(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(out.stdout)
}

pub fn resolve(repo: &Path, rev: &str) -> Result<String, String> {
    let spec = format!("{rev}^{{commit}}");
    Ok(
        git(repo, &["rev-parse", "--verify", "--end-of-options", &spec])?
            .trim()
            .to_string(),
    )
}

/// A file at a commit, or `None` if the commit does not have it.
pub fn file_at(repo: &Path, commit: &str, path: &str) -> Result<Option<Vec<u8>>, String> {
    let listed = git(repo, &["ls-tree", "--name-only", commit, "--", path])?;
    if listed.trim() != path {
        return Ok(None);
    }
    let bytes = git_bytes(repo, &["cat-file", "blob", &format!("{commit}:{path}")])?;
    if bytes.len() as u64 > limits::MAX_FILE_BYTES {
        return Err(format!(
            "{path} at {commit} is larger than {} bytes",
            limits::MAX_FILE_BYTES
        ));
    }
    Ok(Some(bytes))
}

/// The commit's tree with its top-level `.vibecheck` left out, as bundles and
/// evidence records attest it.
pub fn attested_tree(repo: &Path, commit: &str) -> Result<String, String> {
    let full = git(repo, &["rev-parse", &format!("{commit}^{{tree}}")])?
        .trim()
        .to_string();
    let listing = git_bytes(repo, &["ls-tree", "-z", "--full-tree", &full])?;
    let mut kept = Vec::new();
    let mut dropped = false;
    for entry in listing.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        if entry.splitn(2, |b| *b == b'\t').nth(1) == Some(b".vibecheck".as_slice()) {
            dropped = true;
            continue;
        }
        kept.extend_from_slice(entry);
        kept.push(0);
    }
    if !dropped {
        return Ok(full);
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["mktree", "-z"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run git mktree: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        std::io::Write::write_all(&mut stdin, &kept).map_err(|e| format!("git mktree: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("git mktree: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Tracked files at a commit as `(mode, blob, path)`, leaving out `.vibecheck/`.
pub fn tracked(repo: &Path, commit: &str) -> Result<Vec<(String, String, String)>, String> {
    let listing = git_bytes(repo, &["ls-tree", "-r", "-z", "--full-tree", commit])?;
    let mut out = Vec::new();
    for entry in listing.split(|b| *b == 0).filter(|e| !e.is_empty()) {
        let text = String::from_utf8_lossy(entry);
        let (meta, path) = text
            .split_once('\t')
            .ok_or("unexpected git ls-tree output")?;
        let parts: Vec<&str> = meta.split(' ').collect();
        if parts.len() != 3 || path == ".vibecheck" || path.starts_with(".vibecheck/") {
            continue;
        }
        out.push((parts[0].to_string(), parts[2].to_string(), path.to_string()));
    }
    out.sort_by(|a, b| a.2.cmp(&b.2));
    Ok(out)
}

/// A clean copy of one commit, removed when dropped unless kept.
pub struct Copy {
    repo: PathBuf,
    pub path: PathBuf,
    pub keep: bool,
    /// Cache directories moved into the copy, as `(inside, home)`, moved
    /// back home when the copy goes away. Moved rather than linked, so a
    /// relative symlink a build tool writes inside one still resolves.
    caches: Vec<(PathBuf, PathBuf)>,
}

impl Copy {
    pub fn add(repo: &Path, path: &Path, commit: &str) -> Result<Copy, String> {
        if path.exists() {
            git(
                repo,
                &["worktree", "remove", "--force", &path.to_string_lossy()],
            )
            .ok();
            fs::remove_dir_all(path).ok();
        }
        git(
            repo,
            &[
                "worktree",
                "add",
                "--detach",
                "--quiet",
                &path.to_string_lossy(),
                commit,
            ],
        )?;
        Ok(Copy {
            repo: repo.to_path_buf(),
            path: path.to_path_buf(),
            keep: false,
            caches: Vec::new(),
        })
    }

    /// Moves `home` (created if missing) to `rel` inside the copy. `home` must
    /// be on the same filesystem as the copy.
    pub fn adopt_cache(&mut self, home: &Path, rel: &str) -> Result<(), String> {
        let inside = self.path.join(rel);
        if inside.exists() {
            return Err(format!(
                "cache dir `{rel}` is already in the code; it must be an ignored build directory"
            ));
        }
        fs::create_dir_all(home).map_err(|e| format!("{}: {e}", home.display()))?;
        if let Some(parent) = inside.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        fs::rename(home, &inside).map_err(|e| format!("{}: {e}", inside.display()))?;
        self.caches.push((inside, home.to_path_buf()));
        Ok(())
    }

    /// `git status --porcelain` in the copy, untracked files included, for
    /// side effects a run leaves in the code itself.
    pub fn status(&self, skip: &[String]) -> Result<Vec<String>, String> {
        let text = git(
            &self.path,
            &[
                "status",
                "--porcelain=v1",
                "--untracked-files=all",
                "--ignored=matching",
            ],
        )?;
        Ok(text
            .lines()
            .filter(|l| {
                let path = l.get(3..).unwrap_or("");
                !skip
                    .iter()
                    .any(|s| path == s || path.starts_with(&format!("{s}/")))
            })
            .map(str::to_string)
            .collect())
    }
}

impl Drop for Copy {
    fn drop(&mut self) {
        for (inside, home) in &self.caches {
            fs::rename(inside, home).ok();
        }
        if !self.keep {
            git(
                &self.repo,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    &self.path.to_string_lossy(),
                ],
            )
            .ok();
            fs::remove_dir_all(&self.path).ok();
        }
    }
}

#[derive(Debug, Clone)]
pub struct Request<'a> {
    pub command: &'a str,
    pub cwd: &'a Path,
    pub env: &'a BTreeMap<String, String>,
    pub stdin: Option<&'a Path>,
    pub stdout: &'a Path,
    pub stderr: &'a Path,
    pub timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Exit(i32),
    Signal,
    Timeout,
    OutputTooLarge,
}

/// Runs `/bin/sh -c command` in its own process group with exactly `env`.
pub fn run(req: &Request<'_>) -> Result<Ended, String> {
    let out = fs::File::create(req.stdout).map_err(|e| format!("{}: {e}", req.stdout.display()))?;
    let err = fs::File::create(req.stderr).map_err(|e| format!("{}: {e}", req.stderr.display()))?;
    let stdin = match req.stdin {
        Some(p) => Stdio::from(fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?),
        None => Stdio::null(),
    };
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(req.command)
        .current_dir(req.cwd)
        .env_clear()
        .envs(req.env);
    cmd.stdin(stdin).stdout(out).stderr(err);
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cannot start `{}`: {e}", req.command))?;
    let started = Instant::now();
    let pid = child.id();
    loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("waiting for `{}`: {e}", req.command))?
        {
            kill_group(pid);
            return Ok(match status.code() {
                Some(code) => Ended::Exit(code),
                None => Ended::Signal,
            });
        }
        let big = size(req.stdout) > limits::MAX_OUTPUT_BYTES as u64
            || size(req.stderr) > limits::MAX_OUTPUT_BYTES as u64;
        if big || started.elapsed() > req.timeout {
            kill_group(pid);
            child.wait().ok();
            return Ok(if big {
                Ended::OutputTooLarge
            } else {
                Ended::Timeout
            });
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Kills what a command left running in its group, so a stray server from
/// one run cannot answer the next run's requests.
fn kill_group(pid: u32) {
    Command::new("kill")
        .args(["-KILL", "--", &format!("-{pid}")])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok();
}

pub fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>, String> {
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > max {
        return Err(format!("{} is larger than {max} bytes", path.display()));
    }
    Ok(bytes)
}

/// Writes a file whole: a temporary name, then rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = path.with_extension("tmp-vibecheck-behavior");
    fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::File::open(&tmp)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Files under `dir`, relative, sorted; walked with a stack (no recursion).
pub fn list_files(dir: &Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let entries = fs::read_dir(dir.join(&rel))
            .map_err(|e| format!("{}: {e}", dir.join(&rel).display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
            let child = rel.join(entry.file_name());
            let kind = entry
                .file_type()
                .map_err(|e| format!("{}: {e}", child.display()))?;
            if kind.is_dir() {
                stack.push(child);
            } else {
                out.push(child.to_string_lossy().into_owned());
            }
            if out.len() > limits::MAX_SIDE_EFFECT_FILES {
                return Err(format!(
                    "a run left more than {} files",
                    limits::MAX_SIDE_EFFECT_FILES
                ));
            }
        }
    }
    out.sort();
    Ok(out)
}

/// This machine's vibecheck key, the one `vibecheck verify` signs with.
pub fn signing_key() -> Result<ed25519_dalek::SigningKey, String> {
    let dir = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(x) if !x.is_empty() => PathBuf::from(x).join("vibecheck"),
        _ => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?)
            .join(".config/vibecheck"),
    };
    let path = dir.join(SIGNING_KEY_FILE);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "cannot read {} ({e}); run `vibecheck init` first",
            path.display()
        )
    })?;
    decode_signing_key(&text)
}
