//! The two effects `vibecheck adopt` needs beyond the core's traits. The
//! shell implements them (crates/vibecheck/src/adopt_host.rs).

use std::path::{Path, PathBuf};

use vibecheck_core::traits::Fallible;

pub trait Host {
    /// GitHub's JSON for one API path, such as
    /// `repos/o/r/actions/runs?per_page=100`, read with `gh api`.
    fn github(&self, path: &str) -> Fallible<Vec<u8>>;
    /// The body of a public URL, read without credentials, such as GitLab's
    /// or CircleCI's API for a public project. At most `max` bytes.
    fn http_get(&self, url: &str, max: u64) -> Fallible<Vec<u8>>;
    /// A commit whose tree is `commit`'s with the file at `path` set to
    /// `bytes`, and nothing else changed. Made the same way every time.
    /// Fetches one commit by its id from `origin`, such as one on a deleted branch.
    fn fetch_commit(&self, repo: &Path, commit: &str) -> Fallible<()>;
    fn commit_with_file(
        &self,
        repo: &Path,
        commit: &str,
        path: &str,
        bytes: &[u8],
    ) -> Fallible<String>;
    /// Starts an empty PostgreSQL server for one replay, with the
    /// PostgreSQL programs (`initdb`, `pg_ctl`, `createuser`) on PATH, or
    /// in the directory `pg_config --bindir` names:
    /// each of `users` is a superuser, any password is accepted, and it
    /// listens on localhost at a free port. Returns the port, and the
    /// directory it lives in.
    fn start_postgres(&self, users: &[String]) -> Fallible<(u16, PathBuf)>;
    /// Stops a server `start_postgres` started and removes its directory.
    fn stop_postgres(&self, dir: &Path);
}
