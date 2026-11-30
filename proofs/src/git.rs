//! The git and file reads the tool needs, by running `git`.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::record::Input;

pub const MAX_INPUTS: usize = 100_000;

pub struct Repo {
    pub root: PathBuf,
}

fn run_git(dir: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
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

fn line(bytes: Vec<u8>) -> String {
    String::from_utf8_lossy(&bytes).trim().to_string()
}

impl Repo {
    pub fn discover(dir: &Path) -> Result<Repo, String> {
        let root = line(run_git(dir, &["rev-parse", "--show-toplevel"])?);
        Ok(Repo {
            root: PathBuf::from(root),
        })
    }

    pub fn git(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        run_git(&self.root, args)
    }

    pub fn commit_of(&self, rev: &str) -> Result<String, String> {
        Ok(line(self.git(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{commit}}"),
        ])?))
    }

    pub fn merge_base(&self, a: &str, b: &str) -> Option<String> {
        self.git(&["merge-base", "--end-of-options", a, b])
            .ok()
            .map(line)
    }

    /// The commit's tree with the top-level `.vibecheck` entry left out, as
    /// `vibecheck verify` attests it.
    pub fn tree_hash(&self, commit: &str) -> Result<String, String> {
        let full = line(self.git(&["rev-parse", &format!("{commit}^{{tree}}")])?);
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
        let mut child = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["mktree", "-z"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run git mktree: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            std::io::Write::write_all(&mut stdin, &kept).map_err(|e| format!("git mktree: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("git mktree: {e}"))?;
        if !out.status.success() {
            return Err("git mktree failed".into());
        }
        Ok(line(out.stdout))
    }

    pub fn file_at(&self, commit: &str, path: &str) -> Result<Option<String>, String> {
        let spec = format!("{commit}:{path}");
        if self.git(&["cat-file", "-e", &spec]).is_err() {
            return Ok(None);
        }
        let bytes = self.git(&["cat-file", "blob", &spec])?;
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|_| format!("{path} is not UTF-8"))
    }

    /// Every tracked file at `commit` matching a pathspec glob, without
    /// `.vibecheck/`, sorted by path bytes.
    pub fn inputs(&self, commit: &str, patterns: &[String]) -> Result<Vec<Input>, String> {
        let out = self.git(&["ls-tree", "-r", "-z", "--full-tree", commit])?;
        let mut inputs = Vec::new();
        for entry in out.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let text = String::from_utf8_lossy(entry);
            let (head, path) = text.split_once('\t').ok_or("odd ls-tree output")?;
            let mut f = head.split(' ');
            let (mode, _, blob) = (
                f.next().unwrap_or_default(),
                f.next(),
                f.next().unwrap_or_default(),
            );
            if path == ".vibecheck" || path.starts_with(".vibecheck/") {
                continue;
            }
            if !patterns.iter().any(|p| pathspec_glob(p, path)) {
                continue;
            }
            if inputs.len() == MAX_INPUTS {
                return Err(format!("more than {MAX_INPUTS} input files"));
            }
            inputs.push(Input {
                mode: mode.into(),
                blob: blob.into(),
                path: path.into(),
            });
        }
        inputs.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
        inputs.dedup();
        Ok(inputs)
    }

    /// `origin`'s URL without credentials; self-reported.
    pub fn remote_url(&self) -> String {
        let url = self
            .git(&["remote", "get-url", "origin"])
            .map(line)
            .unwrap_or_default();
        match url.split_once("://") {
            Some((scheme, rest)) => match rest.split_once('@') {
                Some((_, host))
                    if !rest.split('/').next().unwrap_or_default().is_empty()
                        && rest.find('@') < rest.find('/') =>
                {
                    format!("{scheme}://{host}")
                }
                _ => url,
            },
            None => url,
        }
    }

    /// Whether tracked files differ from HEAD, outside `.vibecheck/`.
    pub fn dirty(&self) -> Result<bool, String> {
        let out = self.git(&[
            "status",
            "--porcelain",
            "--untracked-files=no",
            "--",
            ".",
            ":(exclude).vibecheck",
        ])?;
        Ok(!out.is_empty())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok {
    /// `**/`: zero or more whole directories.
    AnyDirs,
    /// `**` at the end, or alone: anything.
    All,
    /// `*`: anything but `/`.
    Star,
    /// `?`: one character but `/`.
    One,
    Lit(u8),
}

fn tokens(pattern: &str) -> Vec<Tok> {
    let b = pattern.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let at_start = i == 0 || b[i - 1] == b'/';
        if b[i..].starts_with(b"**") && at_start && b.get(i + 2) == Some(&b'/') {
            out.push(Tok::AnyDirs);
            i += 3;
        } else if b[i..].starts_with(b"**") && at_start && i + 2 == b.len() {
            out.push(Tok::All);
            i += 2;
        } else {
            out.push(match b[i] {
                b'*' => Tok::Star,
                b'?' => Tok::One,
                c => Tok::Lit(c),
            });
            i += 1;
        }
    }
    out
}

/// Whether `path` matches `pattern` as a git `:(glob)` pathspec: `*` and
/// `?` stay inside one directory, `**/` spans directories, a trailing `**`
/// matches everything below, and a pattern also matches every path inside
/// a directory it names.
pub fn pathspec_glob(pattern: &str, path: &str) -> bool {
    let t = tokens(pattern);
    let p = path.as_bytes();
    // m[j] after token i: the first j bytes of path match the first i tokens.
    let mut m = vec![false; p.len() + 1];
    m[0] = true;
    for tok in &t {
        let mut next = vec![false; p.len() + 1];
        for j in 0..=p.len() {
            if !m[j] {
                continue;
            }
            match tok {
                Tok::Lit(c) => {
                    if p.get(j) == Some(c) {
                        next[j + 1] = true;
                    }
                }
                Tok::One => {
                    if p.get(j).is_some_and(|c| *c != b'/') {
                        next[j + 1] = true;
                    }
                }
                Tok::Star => {
                    let mut k = j;
                    next[k] = true;
                    while k < p.len() && p[k] != b'/' {
                        k += 1;
                        next[k] = true;
                    }
                }
                Tok::All => next[j..].iter_mut().for_each(|x| *x = true),
                Tok::AnyDirs => {
                    next[j] = true;
                    for k in j..p.len() {
                        if p[k] == b'/' {
                            next[k + 1] = true;
                        }
                    }
                }
            }
        }
        m = next;
    }
    // A pattern naming a directory matches what is inside it.
    m[p.len()] || (0..p.len()).any(|j| m[j] && p[j] == b'/')
}

#[cfg(test)]
mod tests {
    use super::pathspec_glob as g;

    #[test]
    fn glob_rules() {
        assert!(g("**", "a/b/c.rs"));
        assert!(g(
            "examples/health/core/**",
            "examples/health/core/src/lib.rs"
        ));
        assert!(!g("examples/health/core/**", "examples/health/core2/x"));
        assert!(g("src/**/*.rs", "src/lib.rs") && g("src/**/*.rs", "src/a/b.rs"));
        assert!(!g("src/*.rs", "src/a/b.rs") && g("src/*.rs", "src/b.rs"));
        assert!(g("Cargo.lock", "Cargo.lock") && !g("Cargo.lock", "x/Cargo.lock"));
        assert!(
            g("examples/health", "examples/health/claims.toml"),
            "a directory matches its contents"
        );
        assert!(!g("examples/heal", "examples/health/claims.toml"));
        assert!(g("a?c", "abc") && !g("a?c", "a/c"));
    }
}
