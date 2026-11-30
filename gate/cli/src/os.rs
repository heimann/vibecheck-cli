//! The real implementations of the gate core's two traits: git for the
//! repository, a directory for the gate's state.

use std::fs::{self, File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use vibecheck_gate_core::traits::{Entry, Fallible, Repo, Store};

pub struct GitRepo {
    pub root: PathBuf,
}

impl GitRepo {
    fn git(&self, args: &[&str], input: Option<&[u8]>) -> Fallible<(i32, Vec<u8>, String)> {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&self.root)
            .args(["-c", "core.hooksPath=/dev/null", "--no-optional-locks"])
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for var in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
        ] {
            cmd.env_remove(var);
        }
        let mut child = cmd.spawn().map_err(|e| format!("cannot run git: {e}"))?;
        if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin
                .write_all(bytes)
                .map_err(|e| format!("cannot write to git: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("git failed: {e}"))?;
        Ok((
            out.status.code().unwrap_or(-1),
            out.stdout,
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }

    fn ok(&self, args: &[&str]) -> Fallible<Vec<u8>> {
        let (code, out, err) = self.git(args, None)?;
        if code != 0 {
            return Err(format!("git {} failed: {err}", args.join(" ")));
        }
        Ok(out)
    }

    fn line(&self, args: &[&str]) -> Fallible<String> {
        let out = self.ok(args)?;
        String::from_utf8(out)
            .map(|s| s.trim().to_string())
            .map_err(|_| "git printed non-UTF-8".to_string())
    }
}

impl Repo for GitRepo {
    fn resolve(&self, rev: &str) -> Fallible<Option<String>> {
        let spec = format!("{rev}^{{commit}}");
        let (code, out, _) = self.git(
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &spec,
            ],
            None,
        )?;
        Ok((code == 0).then(|| String::from_utf8_lossy(&out).trim().to_string()))
    }

    fn files(&self, rev: &str) -> Fallible<Vec<Entry>> {
        let out = self.ok(&["ls-tree", "-r", "-z", "--full-tree", rev])?;
        let mut files = Vec::new();
        for item in out.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let text = std::str::from_utf8(item).map_err(|_| "a path is not UTF-8".to_string())?;
            let (meta, path) = text.split_once('\t').ok_or("bad ls-tree line")?;
            let mut parts = meta.split(' ');
            let (Some(mode), Some(kind), Some(oid)) = (parts.next(), parts.next(), parts.next())
            else {
                return Err("bad ls-tree line".into());
            };
            if kind != "blob" {
                // Submodules: their content is not in this repo, so no claim
                // can be about it; they still change the attested tree.
                continue;
            }
            files.push(Entry {
                path: path.to_string(),
                mode: mode.to_string(),
                oid: oid.to_string(),
            });
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn blob(&self, oid: &str, max_bytes: u64) -> Fallible<Vec<u8>> {
        let size: u64 = self
            .line(&["cat-file", "-s", oid])?
            .parse()
            .map_err(|_| "git cat-file -s printed no number".to_string())?;
        if size > max_bytes {
            return Err(format!("blob {oid} is larger than {max_bytes} bytes"));
        }
        self.ok(&["cat-file", "blob", oid])
    }

    fn attested_tree(&self, rev: &str) -> Fallible<String> {
        let full = self.line(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{rev}^{{tree}}"),
        ])?;
        let listing = self.ok(&["ls-tree", "-z", "--full-tree", &full])?;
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
        let (code, out, err) = self.git(&["mktree", "-z"], Some(&kept))?;
        if code != 0 {
            return Err(format!("git mktree failed: {err}"));
        }
        Ok(String::from_utf8_lossy(&out).trim().to_string())
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Fallible<bool> {
        let (code, _, err) = self.git(
            &[
                "merge-base",
                "--is-ancestor",
                "--end-of-options",
                ancestor,
                descendant,
            ],
            None,
        )?;
        match code {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(format!("git merge-base failed: {err}")),
        }
    }
}

/// The gate's state directory. Names never leave it.
pub struct DirStore {
    pub root: PathBuf,
}

impl DirStore {
    fn path(&self, name: &str) -> Fallible<PathBuf> {
        let safe = !name.is_empty()
            && !name.starts_with('/')
            && name
                .split('/')
                .all(|s| !s.is_empty() && s != "." && s != "..");
        if !safe {
            return Err(format!("bad state name {name:?}"));
        }
        Ok(self.root.join(name))
    }

    /// Holds the state lock until the returned file is dropped, so two
    /// deploys or a deploy and a rollback never interleave.
    pub fn lock(&self) -> Fallible<File> {
        fs::create_dir_all(&self.root)
            .map_err(|e| format!("cannot create {}: {e}", self.root.display()))?;
        let path = self.root.join(".lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        file.lock()
            .map_err(|e| format!("cannot lock the gate: {e}"))?;
        Ok(file)
    }
}

fn sync_dir(dir: &Path) -> Fallible<()> {
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| format!("cannot sync {}: {e}", dir.display()))
}

impl Store for DirStore {
    fn read(&self, name: &str, max_bytes: u64) -> Fallible<Option<Vec<u8>>> {
        let path = self.path(name)?;
        match fs::metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
            Ok(m) if m.len() > max_bytes => {
                return Err(format!(
                    "{} is larger than {max_bytes} bytes",
                    path.display()
                ))
            }
            Ok(_) => {}
        }
        fs::read(&path)
            .map(Some)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))
    }

    fn write_atomic(&self, name: &str, bytes: &[u8]) -> Fallible<()> {
        let path = self.path(name)?;
        let dir = path.parent().ok_or("no parent")?.to_path_buf();
        fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let tmp = dir.join(format!(".tmp-{}", std::process::id()));
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
        f.write_all(bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        fs::rename(&tmp, &path)
            .map_err(|e| format!("cannot rename into {}: {e}", path.display()))?;
        sync_dir(&dir)
    }

    fn append_line(&self, name: &str, line: &str) -> Fallible<()> {
        let path = self.path(name)?;
        let mut f = OpenOptions::new()
            .append(true)
            .create(true)
            .open(&path)
            .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        f.write_all(format!("{line}\n").as_bytes())
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("cannot append to {}: {e}", path.display()))
    }

    fn list(&self, dir: &str) -> Fallible<Vec<String>> {
        let path = self.path(dir)?;
        let read = match fs::read_dir(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            other => other.map_err(|e| format!("cannot list {}: {e}", path.display()))?,
        };
        let mut names = Vec::new();
        for entry in read {
            let entry = entry.map_err(|e| format!("cannot list {}: {e}", path.display()))?;
            let name = entry.file_name().to_string_lossy().to_string();
            if !name.starts_with('.') {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }
}

/// Runs a deploy or rollback step with the commit in `VIBECHECK_GATE_COMMIT`.
pub fn run_step(command: &str, cwd: &Path, commit: &str) -> Fallible<()> {
    let status = Command::new("/bin/sh")
        .arg("-c")
        .arg(command)
        .current_dir(cwd)
        .env("VIBECHECK_GATE_COMMIT", commit)
        .stdin(Stdio::null())
        .status()
        .map_err(|e| format!("cannot run {command:?}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{command:?} exited with {status}"))
    }
}
