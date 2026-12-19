//! The thin shell: the only code that touches the OS. Each type implements
//! one of the core's four traits for the real machine.

use std::cell::RefCell;
use std::fs::{self, File, OpenOptions};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt as _;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use vibecheck_core::limits::MAX_GIT_OUTPUT_BYTES;
use vibecheck_core::traits::{
    Clock, CommitInfo, Fallible, FileSystem, Git, Jj, JjCommit, Job, ProcessRunner, RunOutcome,
    RunRequest, SeenProcess,
};

fn err(context: &str, path: &Path, e: std::io::Error) -> String {
    format!("{context} {}: {e}", path.display())
}

pub struct RealClock {
    start: Instant,
}

impl RealClock {
    pub fn new() -> Self {
        RealClock {
            start: Instant::now(),
        }
    }
}

impl Clock for RealClock {
    fn now_unix_ms(&self) -> u64 {
        // A clock before 1970 is reported as 0 rather than aborting the run.
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
    }

    fn monotonic_ms(&self) -> u64 {
        u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

pub struct RealFs;

impl FileSystem for RealFs {
    fn current_dir(&self) -> Fallible<PathBuf> {
        std::env::current_dir().map_err(|e| format!("cannot read the current directory: {e}"))
    }

    fn read(&self, path: &Path, max_bytes: u64) -> Fallible<Vec<u8>> {
        let file = File::open(path).map_err(|e| err("cannot open", path, e))?;
        let mut bytes = Vec::new();
        file.take(max_bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| err("cannot read", path, e))?;
        if bytes.len() as u64 > max_bytes {
            return Err(format!(
                "{} is larger than {max_bytes} bytes",
                path.display()
            ));
        }
        Ok(bytes)
    }

    fn read_exact(&self, path: &Path, len: usize) -> Fallible<Vec<u8>> {
        let mut file = File::open(path).map_err(|e| err("cannot open", path, e))?;
        let mut bytes = vec![0; len];
        file.read_exact(&mut bytes)
            .map_err(|e| err("cannot read", path, e))?;
        Ok(bytes)
    }

    fn exists(&self, path: &Path) -> Fallible<bool> {
        match fs::symlink_metadata(path) {
            Ok(_) => Ok(true),
            // `a/attestation.json/attestation.json`: a file where a directory would be.
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                Ok(false)
            }
            Err(e) => Err(err("cannot stat", path, e)),
        }
    }

    fn create_dir_all(&self, path: &Path) -> Fallible<()> {
        fs::create_dir_all(path).map_err(|e| err("cannot create", path, e))
    }

    fn remove_dir_all(&self, path: &Path) -> Fallible<()> {
        fs::remove_dir_all(path).map_err(|e| err("cannot remove", path, e))
    }

    fn remove_file(&self, path: &Path) -> Fallible<()> {
        fs::remove_file(path).map_err(|e| err("cannot remove", path, e))
    }

    fn rename(&self, from: &Path, to: &Path) -> Fallible<()> {
        fs::rename(from, to)
            .map_err(|e| format!("cannot rename {} to {}: {e}", from.display(), to.display()))
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8], private: bool) -> Fallible<()> {
        self.write_with_mode(path, bytes, if private { 0o600 } else { 0o644 })
    }

    fn write_executable(&self, path: &Path, bytes: &[u8]) -> Fallible<()> {
        self.write_with_mode(path, bytes, 0o755)
    }

    fn append_line(&self, path: &Path, line: &str) -> Fallible<()> {
        let mut file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(path)
            .map_err(|e| err("cannot open", path, e))?;
        file.write_all(format!("{line}\n").as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| err("cannot append to", path, e))
    }

    fn list_dir(&self, path: &Path, max_entries: usize) -> Fallible<Vec<String>> {
        let mut names = Vec::new();
        for entry in fs::read_dir(path).map_err(|e| err("cannot list", path, e))? {
            let entry = entry.map_err(|e| err("cannot list", path, e))?;
            if names.len() == max_entries {
                return Err(format!(
                    "{} has more than {max_entries} entries",
                    path.display()
                ));
            }
            names.push(entry.file_name().to_string_lossy().into_owned());
        }
        names.sort();
        Ok(names)
    }

    fn sync(&self, path: &Path) -> Fallible<()> {
        File::open(path)
            .and_then(|f| f.sync_all())
            .map_err(|e| err("cannot fsync", path, e))
    }
}

impl RealFs {
    /// Temp file with `mode`, fsync, rename, fsync the directory.
    fn write_with_mode(&self, path: &Path, bytes: &[u8], mode: u32) -> Fallible<()> {
        let dir = path
            .parent()
            .ok_or_else(|| format!("{} has no parent directory", path.display()))?;
        let name = path
            .file_name()
            .ok_or_else(|| format!("{} has no file name", path.display()))?;
        let tmp = dir.join(format!(
            ".{}.tmp-{}",
            name.to_string_lossy(),
            std::process::id()
        ));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&tmp)
            .map_err(|e| err("cannot create", &tmp, e))?;
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        if let Err(e) = written {
            let cleanup =
                fs::remove_file(&tmp).map_err(|c| format!("; also could not remove it: {c}"));
            return Err(format!(
                "{}{}",
                err("cannot write", &tmp, e),
                cleanup.err().unwrap_or_default()
            ));
        }
        fs::rename(&tmp, path).map_err(|e| err("cannot rename into", path, e))?;
        self.sync(dir)
    }
}

pub struct RealGit;

impl RealGit {
    /// Runs git with the caller's GIT_* overrides removed and hooks disabled,
    /// so vibecheck sees the repo as committed and runs nothing from it.
    fn git(&self, repo: &Path, args: &[&str]) -> Fallible<(i32, Vec<u8>, String)> {
        self.git_input(repo, args, None)
    }

    /// Like `git`, with `input` on stdin.
    fn git_input(
        &self,
        repo: &Path,
        args: &[&str],
        input: Option<&[u8]>,
    ) -> Fallible<(i32, Vec<u8>, String)> {
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(repo)
            .args(["-c", "core.hooksPath=/dev/null", "--no-optional-locks"])
            .args(args);
        for var in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_CEILING_DIRECTORIES",
            "GIT_NAMESPACE",
            "GIT_COMMON_DIR",
        ] {
            cmd.env_remove(var);
        }
        let stdin = if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        };
        let mut child = cmd
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot run git: {e}"))?;
        if let (Some(bytes), Some(mut pipe)) = (input, child.stdin.take()) {
            // Dropping the pipe closes it, so git sees the end of its input.
            pipe.write_all(bytes)
                .map_err(|e| format!("cannot write to git: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("cannot run git: {e}"))?;
        if out.stdout.len() > MAX_GIT_OUTPUT_BYTES {
            return Err(format!(
                "git {} printed more than {MAX_GIT_OUTPUT_BYTES} bytes",
                args.join(" ")
            ));
        }
        let code = out
            .status
            .code()
            .ok_or_else(|| format!("git {} was killed", args.join(" ")))?;
        Ok((
            code,
            out.stdout,
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }

    fn git_ok(&self, repo: &Path, args: &[&str]) -> Fallible<Vec<u8>> {
        let (code, stdout, stderr) = self.git(repo, args)?;
        if code != 0 {
            return Err(format!("git {} failed: {stderr}", args.join(" ")));
        }
        Ok(stdout)
    }

    pub(crate) fn git_line(&self, repo: &Path, args: &[&str]) -> Fallible<String> {
        let out = self.git_ok(repo, args)?;
        let text = String::from_utf8(out)
            .map_err(|_| format!("git {} printed non-UTF-8", args.join(" ")))?;
        Ok(text.trim_end_matches('\n').to_string())
    }
}

fn path_str(path: &Path) -> Fallible<&str> {
    path.to_str()
        .ok_or_else(|| format!("{} is not valid UTF-8", path.display()))
}

impl Git for RealGit {
    fn repo_root(&self, cwd: &Path) -> Fallible<PathBuf> {
        let line = self
            .git_line(cwd, &["rev-parse", "--show-toplevel"])
            .map_err(|_| format!("{} is not inside a git repository", cwd.display()))?;
        Ok(PathBuf::from(line))
    }

    fn resolve_commit(&self, repo: &Path, rev: &str) -> Fallible<Option<String>> {
        let spec = format!("{rev}^{{commit}}");
        let (code, out, _) = self.git(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &spec,
            ],
        )?;
        if code != 0 {
            return Ok(None);
        }
        Ok(Some(String::from_utf8_lossy(&out).trim().to_string()))
    }

    fn tree_of(&self, repo: &Path, commit: &str) -> Fallible<String> {
        let full = self.git_line(
            repo,
            &[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{commit}^{{tree}}"),
            ],
        )?;
        // Root entries are `<mode> <type> <id>\t<name>`, NUL-terminated.
        let listing = self.git_ok(repo, &["ls-tree", "-z", "--full-tree", &full])?;
        let mut kept = Vec::with_capacity(listing.len());
        let mut dropped = false;
        for entry in listing.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let name = entry.splitn(2, |b| *b == b'\t').nth(1);
            if name == Some(b".vibecheck".as_slice()) {
                dropped = true;
                continue;
            }
            kept.extend_from_slice(entry);
            kept.push(0);
        }
        if !dropped {
            return Ok(full);
        }
        let (code, out, stderr) = self.git_input(repo, &["mktree", "-z"], Some(&kept))?;
        if code != 0 {
            return Err(format!("git mktree failed: {stderr}"));
        }
        String::from_utf8(out)
            .map(|t| t.trim_end().to_string())
            .map_err(|_| "git mktree printed non-UTF-8".to_string())
    }

    fn merge_base(&self, repo: &Path, a: &str, b: &str) -> Fallible<Option<String>> {
        let (code, out, stderr) = self.git(repo, &["merge-base", "--end-of-options", a, b])?;
        match code {
            0 => Ok(Some(String::from_utf8_lossy(&out).trim().to_string())),
            1 => Ok(None),
            _ => Err(format!("git merge-base failed: {stderr}")),
        }
    }

    fn status(&self, repo: &Path, include_untracked: bool) -> Fallible<Vec<u8>> {
        let untracked = if include_untracked {
            "--untracked-files=all"
        } else {
            "--untracked-files=no"
        };
        self.git_ok(
            repo,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--ignore-submodules=none",
                untracked,
                "--",
                ":(exclude,top).vibecheck",
            ],
        )
    }

    fn worktree_add_detached(&self, repo: &Path, path: &Path, commit: &str) -> Fallible<()> {
        self.git_ok(
            repo,
            &[
                "worktree",
                "add",
                "--detach",
                "--quiet",
                path_str(path)?,
                commit,
            ],
        )
        .map(drop)
    }

    fn worktree_remove(&self, repo: &Path, path: &Path) -> Fallible<()> {
        self.git_ok(
            repo,
            &["worktree", "remove", "--force", "--force", path_str(path)?],
        )
        .map(drop)
    }

    fn diff_numstat(&self, repo: &Path, base: &str, head: &str) -> Fallible<Vec<u8>> {
        self.git_ok(
            repo,
            &[
                "diff",
                "--numstat",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                "--no-textconv",
                base,
                head,
                "--",
                ":(exclude,top).vibecheck",
            ],
        )
    }

    fn remote_url(&self, repo: &Path) -> Fallible<Option<String>> {
        let (code, out, stderr) = self.git(repo, &["config", "--get", "remote.origin.url"])?;
        match code {
            0 => Ok(Some(String::from_utf8_lossy(&out).trim().to_string())),
            1 => Ok(None),
            _ => Err(format!("git config failed: {stderr}")),
        }
    }

    fn is_ignored(&self, repo: &Path, path: &Path) -> Fallible<bool> {
        let (code, _, stderr) = self.git(
            repo,
            &["check-ignore", "--quiet", "--no-index", path_str(path)?],
        )?;
        match code {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(format!("git check-ignore failed: {stderr}")),
        }
    }

    fn ls_tree(&self, repo: &Path, commit: &str) -> Fallible<Vec<u8>> {
        self.git_ok(
            repo,
            &[
                "ls-tree",
                "-r",
                "-z",
                "--full-tree",
                "--end-of-options",
                commit,
            ],
        )
    }

    fn read_file_at(
        &self,
        repo: &Path,
        commit: &str,
        path: &str,
        max_bytes: u64,
    ) -> Fallible<Option<Vec<u8>>> {
        // `ls-tree` says whether it is a regular file and how big, before reading it.
        let listing = self.git_ok(repo, &["ls-tree", "-z", "--long", commit, "--", path])?;
        let entry = listing.split(|b| *b == 0).find(|e| !e.is_empty());
        let Some(entry) = entry else {
            return Ok(None);
        };
        let text = String::from_utf8_lossy(entry);
        let (meta, name) = text
            .split_once('\t')
            .ok_or("unexpected git ls-tree output")?;
        let fields: Vec<&str> = meta.split_whitespace().collect();
        if name != path || fields.len() != 4 || fields[1] != "blob" || !fields[0].starts_with("100")
        {
            return Ok(None);
        }
        let size: u64 = fields[3]
            .parse()
            .map_err(|_| "unexpected git ls-tree size")?;
        if size > max_bytes {
            return Err(format!(
                "{path} at {commit} is larger than {max_bytes} bytes"
            ));
        }
        self.git_ok(repo, &["cat-file", "blob", fields[2]])
            .map(Some)
    }

    fn commit_proof(&self, repo: &Path, dirs: &[PathBuf], message: &str) -> Fallible<String> {
        let dirs = dirs
            .iter()
            .map(|d| path_str(d))
            .collect::<Fallible<Vec<&str>>>()?;
        let mut add = vec!["add", "--force", "--"];
        add.extend(&dirs);
        self.git_ok(repo, &add)?;
        let mut commit = vec![
            "commit",
            "--quiet",
            "--no-verify",
            "-m",
            message,
            "--only",
            "--",
        ];
        commit.extend(&dirs);
        let committed = self.git_ok(repo, &commit);
        if let Err(e) = committed {
            let mut reset = vec!["reset", "--quiet", "--"];
            reset.extend(&dirs);
            return Err(match self.git_ok(repo, &reset) {
                Ok(_) => e,
                Err(reset) => format!("{e}; the proof may be left staged: {reset}"),
            });
        }
        self.git_line(repo, &["rev-parse", "--verify", "HEAD"])
    }

    fn ls_dir_at(&self, repo: &Path, commit: &str, dir: &str, max: usize) -> Fallible<Vec<String>> {
        let prefix = format!("{}/", dir.trim_end_matches('/'));
        let listing = self.git_ok(
            repo,
            &[
                "ls-tree",
                "-z",
                "--full-tree",
                "--name-only",
                commit,
                "--",
                &prefix,
            ],
        )?;
        let mut names = Vec::new();
        for entry in listing.split(|b| *b == 0).filter(|e| !e.is_empty()) {
            let name = String::from_utf8_lossy(entry);
            if let Some(rest) = name.strip_prefix(&prefix) {
                if names.len() == max {
                    return Err(format!("{commit}:{dir} has more than {max} entries"));
                }
                names.push(rest.to_string());
            }
        }
        names.sort();
        Ok(names)
    }

    fn commit_info(&self, repo: &Path, commit: &str) -> Fallible<CommitInfo> {
        let out = self.git_ok(repo, &["log", "-1", "--no-walk", LOG_FORMAT, commit, "--"])?;
        parse_log(&out)?
            .pop()
            .ok_or_else(|| format!("git log printed nothing for {commit}"))
    }

    fn log_first_parent(
        &self,
        repo: &Path,
        tip: &str,
        stop: Option<&str>,
        max: usize,
    ) -> Fallible<Vec<CommitInfo>> {
        let limit = format!("--max-count={max}");
        let not = stop.map(|s| format!("^{s}"));
        let mut args = vec!["log", "--first-parent", LOG_FORMAT, &limit, tip];
        if let Some(not) = &not {
            args.push(not);
        }
        args.push("--");
        parse_log(&self.git_ok(repo, &args)?)
    }

    fn rev_list_count(&self, repo: &Path, from: &str, to: &str) -> Fallible<u64> {
        let range = format!("{from}..{to}");
        self.git_line(repo, &["rev-list", "--count", &range, "--"])?
            .parse()
            .map_err(|_| "git rev-list --count printed a non-number".to_string())
    }

    fn commits_touching(&self, repo: &Path, path: &str, max: usize) -> Fallible<Vec<String>> {
        let limit = format!("--max-count={max}");
        let out = self.git_ok(repo, &["log", "--all", "--format=%H", &limit, "--", path])?;
        Ok(String::from_utf8_lossy(&out)
            .lines()
            .map(str::to_string)
            .collect())
    }

    fn refs_under(&self, repo: &Path, prefix: &str) -> Fallible<Vec<(String, String)>> {
        let out = self.git_ok(
            repo,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                prefix.trim_end_matches('/'),
            ],
        )?;
        let mut refs: Vec<(String, String)> = String::from_utf8_lossy(&out)
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(r, c)| (r.to_string(), c.to_string()))
            .collect();
        refs.sort();
        Ok(refs)
    }

    fn fetch_refs(&self, repo: &Path, remote: &str, prefix: &str) -> Fallible<()> {
        let prefix = prefix.trim_end_matches('/');
        let spec = format!("+{prefix}/*:{prefix}/*");
        let (code, _, stderr) = self.git(
            repo,
            &[
                "-c",
                "credential.interactive=never",
                "fetch",
                "--quiet",
                "--no-tags",
                "--no-write-fetch-head",
                remote,
                &spec,
            ],
        )?;
        if code != 0 {
            return Err(format!("git fetch {remote} {spec} failed: {stderr}"));
        }
        Ok(())
    }
}

/// Fields split by 0x1f, one commit per line; `%s` is always one line.
const LOG_FORMAT: &str = "--format=%H%x1f%an%x1f%ct%x1f%s";

fn parse_log(out: &[u8]) -> Fallible<Vec<CommitInfo>> {
    let text = String::from_utf8_lossy(out);
    let mut commits = Vec::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.splitn(4, '\u{1f}').collect();
        let [id, author, time, subject] = f[..] else {
            return Err(format!("git log printed an odd line: {line:?}"));
        };
        commits.push(CommitInfo {
            id: id.to_string(),
            author: author.to_string(),
            committed_unix: time.parse().unwrap_or(0),
            subject: subject.to_string(),
        });
    }
    Ok(commits)
}

/// jj, run as a command. Every call but `snapshot` passes
/// `--ignore-working-copy`, so only `snapshot` ever records files.
pub struct RealJj;

impl RealJj {
    fn jj(&self, repo: &Path, args: &[&str]) -> Fallible<(i32, String, String)> {
        let out = Command::new("jj")
            .arg("-R")
            .arg(repo)
            .args(["--no-pager", "--color=never"])
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run jj: {e}"))?;
        if out.stdout.len() > MAX_GIT_OUTPUT_BYTES {
            return Err(format!("jj {} printed too much", args.join(" ")));
        }
        let code = out
            .status
            .code()
            .ok_or_else(|| format!("jj {} was killed", args.join(" ")))?;
        Ok((
            code,
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
        ))
    }
}

const JJ_TEMPLATE: &str =
    r#"commit_id ++ "\x1f" ++ change_id ++ "\x1f" ++ empty ++ "\x1f" ++ conflict ++ "\n""#;

impl Jj for RealJj {
    fn snapshot(&self, repo: &Path) -> Fallible<()> {
        let (code, _, stderr) = self.jj(repo, &["util", "snapshot"])?;
        if code != 0 {
            return Err(format!("jj could not record your files: {stderr}"));
        }
        // jj exits 0 when it leaves a file out (too large, say), so the
        // working-copy commit would be older than the files on disk.
        if stderr.contains("Refused to snapshot") {
            return Err(format!(
                "jj left some files out of the working-copy commit, so it is not what is on disk: {stderr}"
            ));
        }
        Ok(())
    }

    fn resolve(&self, repo: &Path, rev: &str) -> Fallible<Option<JjCommit>> {
        let (code, out, stderr) = self.jj(
            repo,
            &[
                "log",
                "--ignore-working-copy",
                "--no-graph",
                "-r",
                rev,
                "-T",
                JJ_TEMPLATE,
            ],
        )?;
        if code != 0 {
            if stderr.contains("doesn't exist") || stderr.contains("Failed to parse") {
                return Ok(None);
            }
            return Err(format!("jj log -r {rev} failed: {stderr}"));
        }
        let lines: Vec<&str> = out.lines().filter(|l| !l.is_empty()).collect();
        match lines[..] {
            [] => Ok(None),
            [line] => {
                let f: Vec<&str> = line.split('\u{1f}').collect();
                let [commit, change_id, empty, conflict] = f[..] else {
                    return Err(format!("jj log printed an odd line: {line:?}"));
                };
                Ok(Some(JjCommit {
                    commit: commit.to_string(),
                    change_id: change_id.to_string(),
                    empty: empty == "true",
                    conflict: conflict == "true",
                }))
            }
            _ => Err(format!(
                "{rev:?} names {} commits in jj; name one",
                lines.len()
            )),
        }
    }

    fn earlier_versions(&self, repo: &Path, change_id: &str, max: usize) -> Fallible<Vec<String>> {
        let limit = (max + 1).to_string();
        let (code, out, stderr) = self.jj(
            repo,
            &[
                "evolog",
                "--ignore-working-copy",
                "--no-graph",
                "-r",
                change_id,
                "-n",
                &limit,
                "-T",
                r#"commit.commit_id() ++ "\n""#,
            ],
        )?;
        if code != 0 {
            return Err(format!("jj evolog -r {change_id} failed: {stderr}"));
        }
        Ok(out
            .lines()
            .filter(|l| !l.is_empty())
            .skip(1)
            .map(str::to_string)
            .collect())
    }
}

/// A started check: its process, its request's bounds and when it started.
struct Running {
    job: Job,
    child: Child,
    log_path: PathBuf,
    log_limit_bytes: u64,
    deadline: Instant,
}

#[derive(Default)]
pub struct RealRunner {
    running: RefCell<Vec<Running>>,
    next_job: RefCell<Job>,
    seen: RefCell<Seen>,
}

/// What ran in commands' process groups, read from /proc while they run.
#[derive(Default)]
struct Seen {
    processes: std::collections::BTreeSet<SeenProcess>,
    polls: u64,
}

/// Every this many polls (about 200 ms), the process groups are looked at.
const LOOK_EVERY: u64 = 10;
const MAX_SEEN: usize = 512;
const MAX_SEEN_ARGS: usize = 64;
const MAX_SEEN_ARG_BYTES: usize = 4096;

impl Seen {
    /// Notes the executable and arguments of each process whose group is one
    /// of `groups`. Linux only: without /proc nothing is seen.
    fn look(&mut self, groups: &[u32]) {
        self.polls += 1;
        if self.polls % LOOK_EVERY != 1 || groups.is_empty() {
            return;
        }
        let Ok(dir) = fs::read_dir("/proc") else {
            return;
        };
        for entry in dir.flatten().take(65_536) {
            if self.processes.len() >= MAX_SEEN {
                return;
            }
            let name = entry.file_name();
            let Some(pid) = name
                .to_str()
                .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
            else {
                continue;
            };
            let Ok(stat) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
                continue;
            };
            // Fields after the command name, which is in parentheses: state, ppid, pgrp.
            let Some(rest) = stat.rsplit_once(')').map(|(_, r)| r) else {
                continue;
            };
            let Some(pgrp) = rest
                .split_whitespace()
                .nth(2)
                .and_then(|g| g.parse::<u32>().ok())
            else {
                continue;
            };
            if !groups.contains(&pgrp) {
                continue;
            }
            let Ok(exe) = fs::read_link(format!("/proc/{pid}/exe")) else {
                continue;
            };
            let Ok(cmdline) = fs::read(format!("/proc/{pid}/cmdline")) else {
                continue;
            };
            let args = cmdline
                .split(|b| *b == 0)
                .filter(|a| !a.is_empty())
                .take(MAX_SEEN_ARGS)
                .map(|a| {
                    String::from_utf8_lossy(&a[..a.len().min(MAX_SEEN_ARG_BYTES)]).into_owned()
                })
                .collect();
            self.processes.insert(SeenProcess { exe, args });
        }
    }
}

const POLL: Duration = Duration::from_millis(20);

/// Set by the signal handler; read by the core between steps and by
/// `supervise` while a check runs, so an interrupt cleans up instead of
/// leaving the worktree behind (invariant 5).
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_signal: libc::c_int) {
    // An atomic store is async-signal-safe.
    INTERRUPTED.store(true, Ordering::SeqCst);
}

/// Routes SIGINT, SIGTERM, and SIGHUP to `INTERRUPTED` instead of killing
/// vibecheck. Checks run in their own process groups, so a terminal Ctrl-C
/// reaches only vibecheck (and any git it is running), and vibecheck kills
/// the running check itself.
pub fn install_interrupt_handler() -> Fallible<()> {
    for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: sigaction(2) gets a zeroed struct with only the handler set;
        // the handler does nothing but an atomic store.
        #[allow(unsafe_code)]
        let status = unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal, &action, std::ptr::null_mut())
        };
        if status != 0 {
            return Err(format!("cannot install a handler for signal {signal}"));
        }
    }
    Ok(())
}

/// Starts `/bin/sh -c` for a request in its own process group, with its
/// output going to a log file that must not exist yet.
fn spawn(request: &RunRequest) -> Fallible<Child> {
    let log = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&request.log_path)
        .map_err(|e| err("cannot create log", &request.log_path, e))?;
    let log_err = log
        .try_clone()
        .map_err(|e| err("cannot open log", &request.log_path, e))?;
    let mut command = Command::new("/bin/sh");
    if !request.inherit_env {
        command.env_clear();
    }
    command
        .arg("-c")
        .arg(&request.command)
        .current_dir(&request.cwd)
        .envs(request.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(log)
        .stderr(log_err)
        .process_group(0)
        .spawn()
        .map_err(|e| format!("cannot start /bin/sh: {e}"))
}

impl RealRunner {
    /// Ends `running[at]` as killed at a bound, with its process group gone.
    fn end_at_bound(&self, at: usize, timed_out: bool) -> Fallible<(Job, RunOutcome)> {
        let mut r = self.running.borrow_mut().swap_remove(at);
        kill_group(&r.child);
        let status = r
            .child
            .wait()
            .map_err(|e| format!("cannot wait for check: {e}"))?;
        // A check that exited 0 just as it was killed still failed its bound.
        Ok((
            r.job,
            RunOutcome {
                exit_code: status.code(),
                signal: status.signal(),
                timed_out,
                log_limit_exceeded: !timed_out,
            },
        ))
    }
}

impl ProcessRunner for RealRunner {
    fn run(&self, request: &RunRequest) -> Fallible<RunOutcome> {
        let mut child = spawn(request)?;
        let outcome = supervise(&mut child, request, &self.seen);
        // Whatever the check left running in its process group goes too.
        kill_group(&child);
        outcome
    }

    fn start(&self, request: &RunRequest) -> Fallible<Job> {
        let child = spawn(request)?;
        let job = {
            let mut next = self.next_job.borrow_mut();
            *next += 1;
            *next
        };
        self.running.borrow_mut().push(Running {
            job,
            child,
            log_path: request.log_path.clone(),
            log_limit_bytes: request.log_limit_bytes,
            deadline: Instant::now() + Duration::from_millis(request.timeout_ms),
        });
        Ok(job)
    }

    /// Polls every started check until one ends. Bounded: each check has a
    /// deadline, so the loop ends by the latest deadline plus one poll.
    fn wait_any(&self) -> Fallible<(Job, RunOutcome)> {
        let latest = self
            .running
            .borrow()
            .iter()
            .map(|r| r.deadline)
            .max()
            .ok_or("no check is running")?;
        let polls =
            latest.saturating_duration_since(Instant::now()).as_millis() / POLL.as_millis() + 2;
        for _ in 0..polls {
            if INTERRUPTED.load(Ordering::SeqCst) {
                self.stop_all();
                return Err("interrupted".into());
            }
            let groups: Vec<u32> = self.running.borrow().iter().map(|r| r.child.id()).collect();
            self.seen.borrow_mut().look(&groups);
            let len = self.running.borrow().len();
            for at in 0..len {
                let ended = {
                    let mut running = self.running.borrow_mut();
                    let r = &mut running[at];
                    r.child
                        .try_wait()
                        .map_err(|e| format!("cannot wait for check: {e}"))?
                        .map(|status| (r.job, status))
                };
                if let Some((job, status)) = ended {
                    let r = self.running.borrow_mut().swap_remove(at);
                    // Whatever the check left running in its process group goes too.
                    kill_group(&r.child);
                    return Ok((
                        job,
                        RunOutcome {
                            exit_code: status.code(),
                            signal: status.signal(),
                            timed_out: false,
                            log_limit_exceeded: false,
                        },
                    ));
                }
                let (log_path, limit, deadline) = {
                    let running = self.running.borrow();
                    let r = &running[at];
                    (r.log_path.clone(), r.log_limit_bytes, r.deadline)
                };
                let log_len = fs::metadata(&log_path)
                    .map_err(|e| err("cannot stat log", &log_path, e))?
                    .len();
                if log_len > limit {
                    return self.end_at_bound(at, false);
                }
                if Instant::now() >= deadline {
                    return self.end_at_bound(at, true);
                }
            }
            std::thread::sleep(POLL);
        }
        // Past every deadline: the next call ends the first one as timed out.
        self.end_at_bound(0, true)
    }

    fn stop_all(&self) {
        for mut r in self.running.borrow_mut().drain(..) {
            kill_group(&r.child);
            let _status = r.child.wait();
        }
    }

    fn interrupted(&self) -> bool {
        INTERRUPTED.load(Ordering::SeqCst)
    }

    fn env_var(&self, name: &str) -> Option<String> {
        std::env::var_os(name).and_then(|v| v.into_string().ok())
    }

    fn env_vars(&self) -> Vec<(String, String)> {
        std::env::vars_os()
            .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
            .collect()
    }

    fn stderr_line(&self, line: &str) {
        eprintln!("{line}");
    }

    fn take_seen(&self) -> Vec<SeenProcess> {
        let mut seen = self.seen.borrow_mut();
        seen.polls = 0;
        std::mem::take(&mut seen.processes).into_iter().collect()
    }
}

/// Waits for the child, killing it at the timeout or the log bound. The loop
/// is bounded by the timeout: at most `timeout / POLL` iterations plus one.
fn supervise(
    child: &mut Child,
    request: &RunRequest,
    seen: &RefCell<Seen>,
) -> Fallible<RunOutcome> {
    let start = Instant::now();
    let limit = Duration::from_millis(request.timeout_ms);
    let max_polls = request.timeout_ms / 20 + 2;
    let mut timed_out = false;
    let mut log_limit_exceeded = false;
    for _ in 0..max_polls {
        seen.borrow_mut().look(&[child.id()]);
        if let Some(status) = child
            .try_wait()
            .map_err(|e| format!("cannot wait for check: {e}"))?
        {
            return Ok(RunOutcome {
                exit_code: status.code(),
                signal: status.signal(),
                timed_out,
                log_limit_exceeded,
            });
        }
        if INTERRUPTED.load(Ordering::SeqCst) {
            kill_group(child);
            let _status = child.wait();
            return Err("interrupted".into());
        }
        let log_len = fs::metadata(&request.log_path)
            .map_err(|e| err("cannot stat log", &request.log_path, e))?
            .len();
        if log_len > request.log_limit_bytes {
            log_limit_exceeded = true;
            break;
        }
        if start.elapsed() >= limit {
            timed_out = true;
            break;
        }
        std::thread::sleep(POLL);
    }
    timed_out |= !log_limit_exceeded;
    kill_group(child);
    let status = child
        .wait()
        .map_err(|e| format!("cannot wait for check: {e}"))?;
    // A check that exited 0 just as it was killed still failed its bound.
    Ok(RunOutcome {
        exit_code: status.code(),
        signal: status.signal(),
        timed_out,
        log_limit_exceeded,
    })
}

/// SIGKILL to the child's whole process group (it leads its own group).
fn kill_group(child: &Child) {
    let Ok(pid) = libc::pid_t::try_from(child.id()) else {
        return;
    };
    // SAFETY: kill(2) takes plain integers and touches no memory. The group id
    // is the child's pid because it was spawned with process_group(0).
    #[allow(unsafe_code)]
    let _status = unsafe { libc::kill(-pid, libc::SIGKILL) };
}
