//! The few git reads the exporter needs. It only reads the repository.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use vibecheck_core::limits::MAX_GIT_OUTPUT_BYTES;

pub struct Repo {
    pub root: PathBuf,
}

/// One commit in the exported range, as git records it. Names, emails,
/// dates and messages are whatever the committer typed: self-reported.
#[derive(Debug, Clone)]
pub struct CommitInfo {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub author_date: String,
    pub committer: String,
    pub subject: String,
    /// `Key: value` trailers, such as `Co-authored-by` or `Amp-Thread-ID`.
    pub trailers: Vec<String>,
}

impl Repo {
    pub fn open(dir: &Path) -> Result<Repo, String> {
        let out = run(dir, &["rev-parse", "--show-toplevel"], None)?;
        Ok(Repo {
            root: PathBuf::from(text(out)?.trim()),
        })
    }

    pub fn git(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        run(&self.root, args, None)
    }

    pub fn line(&self, args: &[&str]) -> Result<String, String> {
        Ok(text(self.git(args)?)?.trim().to_string())
    }

    pub fn resolve(&self, rev: &str) -> Result<String, String> {
        self.line(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ])
        .map_err(|_| format!("{rev:?} does not name a commit"))
    }

    /// Commits reachable from `head` and not from `base`, oldest first.
    pub fn range(&self, base: &str, head: &str) -> Result<Vec<String>, String> {
        let out = self.line(&[
            "rev-list",
            "--reverse",
            "--topo-order",
            &format!("{base}..{head}"),
        ])?;
        Ok(out.lines().map(str::to_string).collect())
    }

    /// The tree vibecheck attests: the commit's tree without its top-level
    /// `.vibecheck` entry. The same rule as `tree_of` in crates/vibecheck/src/os.rs.
    pub fn attested_tree(&self, commit: &str) -> Result<String, String> {
        let full = self.line(&["rev-parse", "--verify", &format!("{commit}^{{tree}}")])?;
        let listing = self.git(&["ls-tree", "-z", "--full-tree", &full])?;
        let mut kept = Vec::with_capacity(listing.len());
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
        let out = run(&self.root, &["mktree", "-z"], Some(&kept))?;
        Ok(text(out)?.trim().to_string())
    }

    pub fn commit_info(&self, id: &str) -> Result<CommitInfo, String> {
        let format = "%P%x00%an <%ae>%x00%aI%x00%cn <%ce>%x00%s%x00%(trailers:only,unfold)";
        let out = self.git(&["show", "-s", &format!("--format={format}"), id])?;
        let out = text(out)?;
        let fields: Vec<&str> = out.split('\0').collect();
        if fields.len() != 6 {
            return Err(format!("cannot read commit {id}"));
        }
        Ok(CommitInfo {
            id: id.to_string(),
            parents: fields[0].split_whitespace().map(str::to_string).collect(),
            author: fields[1].to_string(),
            author_date: fields[2].to_string(),
            committer: fields[3].to_string(),
            subject: fields[4].to_string(),
            trailers: fields[5]
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect(),
        })
    }

    /// `(mode, type, id, path)` for every entry under `dir` at `rev`, recursively.
    pub fn list_files(&self, rev: &str, dir: &str) -> Result<Vec<(String, String)>, String> {
        let out = self.git(&["ls-tree", "-r", "-z", "--full-tree", rev, "--", dir])?;
        let mut files = Vec::new();
        for entry in out.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let entry = std::str::from_utf8(entry).map_err(|_| "git printed a non-UTF-8 path")?;
            let (meta, path) = entry.split_once('\t').ok_or("bad git ls-tree line")?;
            let meta: Vec<&str> = meta.split(' ').collect();
            if meta.len() != 3 {
                return Err("bad git ls-tree line".into());
            }
            if meta[1] != "blob" {
                return Err(format!("{path} is a {}, not a file", meta[1]));
            }
            files.push((meta[2].to_string(), path.to_string()));
        }
        Ok(files)
    }

    /// `(mode, id, path)` for every file at `rev`, recursively.
    pub fn entries(&self, rev: &str) -> Result<Vec<(String, String, String)>, String> {
        let out = self.git(&["ls-tree", "-r", "-z", "--full-tree", rev])?;
        let mut files = Vec::new();
        for entry in out.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let entry = std::str::from_utf8(entry).map_err(|_| "git printed a non-UTF-8 path")?;
            let (meta, path) = entry.split_once('\t').ok_or("bad git ls-tree line")?;
            let meta: Vec<&str> = meta.split(' ').collect();
            if meta.len() != 3 {
                return Err("bad git ls-tree line".into());
            }
            files.push((meta[0].to_string(), meta[2].to_string(), path.to_string()));
        }
        Ok(files)
    }

    pub fn blob(&self, id: &str) -> Result<Vec<u8>, String> {
        self.git(&["cat-file", "blob", id])
    }

    /// Every blob each file under `dir` has held in `head`'s history, by
    /// path, newest first, as `(path, blob)` from one `git log --raw`.
    pub fn file_history(&self, head: &str, dir: &str) -> Result<Vec<(String, String)>, String> {
        let out = self.git(&[
            "log",
            "--format=",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-renames",
            "--end-of-options",
            head,
            "--",
            dir,
        ])?;
        let mut found = Vec::new();
        let mut fields = out.split(|b| *b == 0).filter(|e| !e.is_empty());
        while let Some(meta) = fields.next() {
            let meta = std::str::from_utf8(meta).map_err(|_| "git printed a non-UTF-8 line")?;
            let path = fields.next().ok_or("bad git log --raw line")?;
            let path = std::str::from_utf8(path).map_err(|_| "git printed a non-UTF-8 path")?;
            let blob = meta.split(' ').nth(3).ok_or("bad git log --raw line")?;
            if blob.bytes().any(|b| b != b'0') {
                found.push((path.to_string(), blob.to_string()));
            }
        }
        Ok(found)
    }

    /// Refs under `prefix`, such as `refs/vibecheck/results/`.
    pub fn refs(&self, prefix: &str) -> Result<Vec<String>, String> {
        let out = self.line(&["for-each-ref", "--format=%(refname)", prefix])?;
        Ok(out.lines().map(str::to_string).collect())
    }

    pub fn remote_url(&self) -> Option<String> {
        self.line(&["remote", "get-url", "origin"]).ok()
    }
}

fn text(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes).map_err(|_| "git printed non-UTF-8 output".to_string())
}

fn run(dir: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let mut child = Command::new("git")
        .arg("-c")
        .arg("core.quotePath=false")
        .args(args)
        .current_dir(dir)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin
            .write_all(bytes)
            .map_err(|e| format!("cannot write to git: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("git failed: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if out.stdout.len() > MAX_GIT_OUTPUT_BYTES {
        return Err(format!(
            "git {} printed more than {MAX_GIT_OUTPUT_BYTES} bytes",
            args.join(" ")
        ));
    }
    Ok(out.stdout)
}
