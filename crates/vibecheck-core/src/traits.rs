//! The four effect traits. Everything the core does to the outside world goes
//! through these; the shell implements them for real, the simulator (phase 2)
//! implements them from a seed with injected faults.

use std::path::{Path, PathBuf};

pub type Fallible<T> = Result<T, String>;

pub trait Clock {
    /// Wall-clock time, for `started_at` and `finished_at`.
    fn now_unix_ms(&self) -> u64;
    /// Monotonic time, for durations.
    fn monotonic_ms(&self) -> u64;
}

pub trait FileSystem {
    fn current_dir(&self) -> Fallible<PathBuf>;
    /// Reads a whole file, failing if it is larger than `max_bytes`.
    fn read(&self, path: &Path, max_bytes: u64) -> Fallible<Vec<u8>>;
    /// Reads exactly `len` bytes, such as from `/dev/urandom`.
    fn read_exact(&self, path: &Path, len: usize) -> Fallible<Vec<u8>>;
    fn exists(&self, path: &Path) -> Fallible<bool>;
    fn create_dir_all(&self, path: &Path) -> Fallible<()>;
    fn remove_dir_all(&self, path: &Path) -> Fallible<()>;
    fn remove_file(&self, path: &Path) -> Fallible<()>;
    fn rename(&self, from: &Path, to: &Path) -> Fallible<()>;
    /// Temp file, fsync, rename, fsync the directory. `private` means mode 0600.
    fn write_atomic(&self, path: &Path, bytes: &[u8], private: bool) -> Fallible<()>;
    /// `write_atomic` with mode 0755, for a script git records as executable.
    fn write_executable(&self, path: &Path, bytes: &[u8]) -> Fallible<()>;
    /// Appends one line and fsyncs.
    fn append_line(&self, path: &Path, line: &str) -> Fallible<()>;
    /// fsyncs a file or directory written by someone else, such as a check's log.
    fn sync(&self, path: &Path) -> Fallible<()>;
    /// The names in a directory, sorted, failing past `max_entries`.
    fn list_dir(&self, path: &Path, max_entries: usize) -> Fallible<Vec<String>>;
}

/// One commit as `git log` describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    pub id: String,
    /// Self-reported by whoever made the commit.
    pub author: String,
    pub committed_unix: u64,
    pub subject: String,
}

pub trait Git {
    fn repo_root(&self, cwd: &Path) -> Fallible<PathBuf>;
    /// Resolves `rev` to a commit id, or `None` if it does not name a commit.
    fn resolve_commit(&self, repo: &Path, rev: &str) -> Fallible<Option<String>>;
    /// The tree a bundle attests: the commit's tree without its top-level
    /// `.vibecheck` entry, so committing a proof does not change it.
    fn tree_of(&self, repo: &Path, commit: &str) -> Fallible<String>;
    fn merge_base(&self, repo: &Path, a: &str, b: &str) -> Fallible<Option<String>>;
    /// `git status --porcelain`, with or without untracked files, leaving out
    /// `.vibecheck/`; empty means clean.
    fn status(&self, repo: &Path, include_untracked: bool) -> Fallible<Vec<u8>>;
    fn worktree_add_detached(&self, repo: &Path, path: &Path, commit: &str) -> Fallible<()>;
    fn worktree_remove(&self, repo: &Path, path: &Path) -> Fallible<()>;
    /// `git diff --numstat -z --no-renames base head`, leaving out `.vibecheck/`.
    fn diff_numstat(&self, repo: &Path, base: &str, head: &str) -> Fallible<Vec<u8>>;
    fn remote_url(&self, repo: &Path) -> Fallible<Option<String>>;
    fn is_ignored(&self, repo: &Path, path: &Path) -> Fallible<bool>;
    /// `git ls-tree -r -z --full-tree <commit>`: every tracked file.
    fn ls_tree(&self, repo: &Path, commit: &str) -> Fallible<Vec<u8>>;
    /// A regular file's bytes as committed, or `None` if `commit` has no
    /// regular file at `path`. Fails if it is larger than `max_bytes`.
    fn read_file_at(
        &self,
        repo: &Path,
        commit: &str,
        path: &str,
        max_bytes: u64,
    ) -> Fallible<Option<Vec<u8>>>;
    /// Adds `dir` (inside `.vibecheck/`, so ignored) and commits only it on
    /// the current branch, leaving every other path as it is. Returns the
    /// new commit. On failure the index is restored as far as possible.
    /// Commits exactly `dirs` (all under `.vibecheck/`), nothing else staged.
    fn commit_proof(&self, repo: &Path, dirs: &[PathBuf], message: &str) -> Fallible<String>;

    // Read-only queries for looking up evidence.

    /// The names directly under directory `dir` in `commit`, sorted; empty
    /// when there is no such directory.
    fn ls_dir_at(&self, repo: &Path, commit: &str, dir: &str, max: usize) -> Fallible<Vec<String>>;
    /// `commit` itself, described.
    fn commit_info(&self, repo: &Path, commit: &str) -> Fallible<CommitInfo>;
    /// Commits from `tip` back along first parents, newest first, stopping
    /// before `stop` (excluded) or after `max`.
    fn log_first_parent(
        &self,
        repo: &Path,
        tip: &str,
        stop: Option<&str>,
        max: usize,
    ) -> Fallible<Vec<CommitInfo>>;
    /// How many commits `to` has that `from` does not (`git rev-list --count from..to`).
    fn rev_list_count(&self, repo: &Path, from: &str, to: &str) -> Fallible<u64>;
    /// Every commit on any ref that changed `path`, newest first, at most `max`.
    fn commits_touching(&self, repo: &Path, path: &str, max: usize) -> Fallible<Vec<String>>;
    /// Local refs whose names start with `prefix`, with their commits, sorted.
    fn refs_under(&self, repo: &Path, prefix: &str) -> Fallible<Vec<(String, String)>>;
    /// Fetches the refs under `prefix` from `remote` into the same local
    /// names, replacing them.
    fn fetch_refs(&self, repo: &Path, remote: &str, prefix: &str) -> Fallible<()>;
}

/// One jj commit, as jj sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JjCommit {
    pub commit: String,
    pub change_id: String,
    pub empty: bool,
    pub conflict: bool,
}

/// jj, for repos colocated with git. Git still does everything else: jj
/// only names commits and records the working copy.
pub trait Jj {
    /// Records the files on disk into the working-copy commit. An error when
    /// jj fails or leaves any file out, so nothing older than what is on
    /// screen is ever taken as current.
    fn snapshot(&self, repo: &Path) -> Fallible<()>;
    /// Resolves a jj revision (change id, bookmark, `@`) that names exactly
    /// one commit, or `None` when it names none. Never snapshots.
    fn resolve(&self, repo: &Path, rev: &str) -> Fallible<Option<JjCommit>>;
    /// Earlier commits of the same change, newest first, without the current one.
    fn earlier_versions(&self, repo: &Path, change_id: &str, max: usize) -> Fallible<Vec<String>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRequest {
    /// Run with `/bin/sh -c`.
    pub command: String,
    pub cwd: PathBuf,
    /// The whole environment of the child, unless `inherit_env`.
    pub env: Vec<(String, String)>,
    /// Add `env` to vibecheck's own environment instead. Only for vibecheck's
    /// own commands, never for checks.
    pub inherit_env: bool,
    /// Combined stdout and stderr go here. The file must not exist yet.
    pub log_path: PathBuf,
    pub timeout_ms: u64,
    pub log_limit_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunOutcome {
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub log_limit_exceeded: bool,
}

/// Names a command started with `ProcessRunner::start`.
pub type Job = u64;

pub trait ProcessRunner {
    /// Runs one command to completion or until a bound is hit. An `Err` means
    /// the command could not be run at all, not that it failed. On an
    /// interrupt the command's process group is killed and this returns `Err`.
    fn run(&self, request: &RunRequest) -> Fallible<RunOutcome>;
    /// Starts a command, under the same rules as `run`, and returns at once;
    /// `wait_any` reports how it ends. Several may run together.
    fn start(&self, request: &RunRequest) -> Fallible<Job>;
    /// Waits until one started command ends, by itself or at its timeout or
    /// log bound, and returns it. On an interrupt every started command's
    /// process group is killed and this returns `Err`, as it does when
    /// nothing is running.
    fn wait_any(&self) -> Fallible<(Job, RunOutcome)>;
    /// Kills every started command's process group and forgets it, for a run
    /// that stops before they end.
    fn stop_all(&self);
    /// True once vibecheck has received SIGINT, SIGTERM, or SIGHUP.
    fn interrupted(&self) -> bool;
    /// Reads a variable from vibecheck's own environment.
    fn env_var(&self, name: &str) -> Option<String>;
    /// vibecheck's whole environment, to look for its values in logs.
    fn env_vars(&self) -> Vec<(String, String)>;
    /// Progress output for the person or agent watching.
    fn stderr_line(&self, line: &str);
    /// The programs seen running in started commands' process groups since
    /// the last call, each once, and forgets them. Sampled while commands
    /// run, so a short-lived one can be missed; a runner that cannot look
    /// sees nothing.
    fn take_seen(&self) -> Vec<SeenProcess> {
        Vec::new()
    }
}

/// One program a command ran: its executable file and its arguments.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SeenProcess {
    pub exe: PathBuf,
    pub args: Vec<String>,
}

/// The traits together, so flows take one argument.
pub struct World<'a> {
    pub clock: &'a dyn Clock,
    pub fs: &'a dyn FileSystem,
    pub git: &'a dyn Git,
    pub proc: &'a dyn ProcessRunner,
    pub jj: &'a dyn Jj,
}
