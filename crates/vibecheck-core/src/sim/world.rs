//! The simulated machine: an in-memory filesystem, a git repository, a clock,
//! and a process runner, all driven by one seeded generator. It implements
//! the core's four traits, so the real flows run against it unchanged.
//!
//! Every trait call is one numbered "op". With faults on, an op can fail,
//! partly happen, crash the process (every later op fails with no effect and
//! stderr goes nowhere), deliver an interrupt, or jump the clock.

use std::cell::{RefCell, RefMut};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::sim::rng::Rng;
use crate::time::MAX_UNIX_MS;
use crate::traits::{
    Clock, CommitInfo, Fallible, FileSystem, Git, Jj, JjCommit, Job, ProcessRunner, RunOutcome,
    RunRequest,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Dir,
    File(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct Commit {
    pub tree: String,
    pub files: BTreeMap<String, Vec<u8>>,
}

/// The faults the spec lists, plus plain op failures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fault {
    Crash,
    Interrupt,
    ClockJump,
    OpError,
    PartialWrite,
    DiskFullMidLog,
    Hang,
    Killed,
    SignalExit,
    LogLimit,
    EditsTree,
    RenameFails,
    WorktreeAddFails,
    WorktreeRemoveFails,
}

/// What a check really did, independent of what the bundle says.
#[derive(Debug, Clone)]
pub struct Truth {
    pub run: usize,
    pub log_path: PathBuf,
    pub outcome: RunOutcome,
    pub log: Vec<u8>,
    pub edited_tree: bool,
    /// Monotonic start and end, to check what ran at the same time.
    pub started: u64,
    pub ended: u64,
}

pub struct State {
    pub rng: Rng,
    pub fs: BTreeMap<PathBuf, Node>,
    pub repo: PathBuf,
    pub commits: BTreeMap<String, Commit>,
    /// Oldest first; the merge-base of two commits is the older one.
    pub history: Vec<String>,
    pub refs: BTreeMap<String, String>,
    pub worktrees: BTreeMap<PathBuf, String>,
    pub remote: Option<String>,
    pub env: BTreeMap<String, String>,
    pub ops: u64,
    pub mono: u64,
    pub wall_ms: u64,
    pub wall_jump: i128,
    pub faults_on: bool,
    pub per_mille: u64,
    pub crash_at: Option<u64>,
    pub interrupt_at: Option<u64>,
    pub jump_at: Option<u64>,
    /// Write ops left that fail with "no space left on device".
    pub disk_full: u64,
    pub crashed: bool,
    pub interrupted: bool,
    pub stderr: Vec<String>,
    pub truths: Vec<Truth>,
    pub run: usize,
    pub worktrees_tried: Vec<PathBuf>,
    pub hits: Vec<(Fault, String)>,
    /// Test of the checker itself: the runner reports success whatever happened.
    pub lie: bool,
    /// Started checks still running: job, monotonic end, outcome.
    pub jobs: Vec<(Job, u64, RunOutcome)>,
    pub next_job: Job,
}

pub struct Sim {
    pub state: RefCell<State>,
}

struct Gate {
    fault: bool,
    interrupt: bool,
}

const CRASHED: &str = "simulated crash: the process is gone";

impl State {
    fn hit(&mut self, fault: Fault, op: &str) {
        self.hits.push((fault, op.to_string()));
    }

    fn jump_clock(&mut self, op: &str) {
        self.hit(Fault::ClockJump, op);
        match self.rng.below(4) {
            0 => self.wall_jump -= i128::from(self.rng.range(1, self.wall_ms)),
            1 => self.wall_jump += i128::from(self.rng.range(1, 400 * 86_400_000)),
            2 => self.wall_jump = i128::from(MAX_UNIX_MS) - i128::from(self.wall_ms),
            _ => self.mono += self.rng.range(1, 3 * 3600 * 1000),
        }
    }

    fn take_space(&mut self) -> Fallible<()> {
        if self.disk_full > 0 {
            self.disk_full -= 1;
            return Err("no space left on device".into());
        }
        Ok(())
    }

    fn is_dir(&self, path: &Path) -> bool {
        matches!(self.fs.get(path), Some(Node::Dir))
    }

    fn parent_dir(&self, path: &Path) -> Fallible<()> {
        match path.parent() {
            Some(p) if self.is_dir(p) => Ok(()),
            _ => Err(format!("{}: no such directory", path.display())),
        }
    }

    pub fn subtree(&self, root: &Path) -> Vec<PathBuf> {
        self.fs
            .keys()
            .filter(|k| k.starts_with(root))
            .cloned()
            .collect()
    }

    pub fn put_file(&mut self, path: &Path, bytes: Vec<u8>) -> Fallible<()> {
        self.parent_dir(path)?;
        if self.is_dir(path) {
            return Err(format!("{} is a directory", path.display()));
        }
        self.fs.insert(path.to_path_buf(), Node::File(bytes));
        Ok(())
    }

    pub fn mkdirs(&mut self, path: &Path) -> Fallible<()> {
        let mut chain: Vec<&Path> = path.ancestors().collect();
        chain.reverse();
        for dir in chain {
            match self.fs.get(dir) {
                None => {
                    self.fs.insert(dir.to_path_buf(), Node::Dir);
                }
                Some(Node::Dir) => {}
                Some(_) => return Err(format!("{} is not a directory", dir.display())),
            }
        }
        Ok(())
    }

    fn remove_tree(&mut self, root: &Path) {
        for k in self.subtree(root) {
            self.fs.remove(&k);
        }
    }

    /// Removes some of a tree, as a removal that fails halfway does.
    fn remove_some(&mut self, root: &Path) {
        for k in self.subtree(root).into_iter().rev() {
            if self.rng.chance(500) {
                self.fs.remove(&k);
            }
        }
    }

    fn rename_tree(&mut self, from: &Path, to: &Path) -> Fallible<()> {
        if !self.fs.contains_key(from) || to.starts_with(from) {
            return Err(format!("cannot rename {}", from.display()));
        }
        self.parent_dir(to)?;
        if self.fs.contains_key(to) {
            let replaceable = match (self.fs.get(from), self.fs.get(to)) {
                (Some(Node::Dir), Some(Node::Dir)) => self.subtree(to).len() == 1,
                (Some(Node::Dir), _) | (_, Some(Node::Dir)) => false,
                _ => true,
            };
            if !replaceable {
                return Err(format!("cannot rename onto {}", to.display()));
            }
            self.fs.remove(to);
        }
        for k in self.subtree(from) {
            let node = self.fs.remove(&k).ok_or("vanished")?;
            let rel = k.strip_prefix(from).map_err(|_| "bad prefix")?;
            let dest = if rel.as_os_str().is_empty() {
                to.to_path_buf()
            } else {
                to.join(rel)
            };
            self.fs.insert(dest, node);
        }
        Ok(())
    }

    fn commit(&self, id: &str) -> Fallible<&Commit> {
        self.commits
            .get(id)
            .ok_or_else(|| format!("no commit {id}"))
    }

    /// Porcelain-like status of `root` against `commit`.
    fn status_of(&self, root: &Path, commit: &str, untracked: bool) -> Fallible<Vec<u8>> {
        let files = &self.commit(commit)?.files;
        let mut out = Vec::new();
        for (rel, bytes) in files {
            if rel.starts_with(".vibecheck/") {
                continue;
            }
            if self.fs.get(&root.join(rel)) != Some(&Node::File(bytes.clone())) {
                out.extend_from_slice(format!(" M {rel}\0").as_bytes());
            }
        }
        if untracked {
            let skip = [root.join(".git"), root.join(".vibecheck")];
            for (path, node) in &self.fs {
                let rel = path.strip_prefix(root).ok().and_then(Path::to_str);
                let Some(rel) = rel else { continue };
                let hidden = skip.iter().any(|s| path.starts_with(s));
                if !hidden && *node != Node::Dir && !files.contains_key(rel) {
                    out.extend_from_slice(format!("?? {rel}\0").as_bytes());
                }
            }
        }
        Ok(out)
    }
}

impl Sim {
    fn gate(&self, op: &str) -> Fallible<Gate> {
        let mut s = self.state.borrow_mut();
        s.ops += 1;
        s.mono += 1;
        if s.crashed {
            return Err(CRASHED.into());
        }
        let quiet = Gate {
            fault: false,
            interrupt: false,
        };
        if !s.faults_on {
            return Ok(quiet);
        }
        let n = s.ops;
        if s.crash_at == Some(n) {
            s.crashed = true;
            s.hit(Fault::Crash, op);
            return Err(CRASHED.into());
        }
        if s.jump_at == Some(n) {
            s.jump_clock(op);
        }
        let interrupt = s.interrupt_at == Some(n);
        if interrupt {
            s.interrupted = true;
            s.hit(Fault::Interrupt, op);
        }
        let per_mille = s.per_mille;
        let fault = s.rng.chance(per_mille);
        Ok(Gate { fault, interrupt })
    }

    /// An op whose only fault is failing outright.
    fn op(&self, name: &str) -> Fallible<RefMut<'_, State>> {
        let gate = self.gate(name)?;
        let mut s = self.state.borrow_mut();
        if gate.fault {
            s.hit(Fault::OpError, name);
            return Err(format!("simulated failure of {name}"));
        }
        Ok(s)
    }

    /// A git op: an interrupt kills git, since it shares vibecheck's group.
    fn git_op(&self, name: &str) -> Fallible<RefMut<'_, State>> {
        let gate = self.gate(name)?;
        let mut s = self.state.borrow_mut();
        if gate.interrupt {
            return Err(format!("git {name} was killed by SIGINT"));
        }
        if gate.fault {
            s.hit(Fault::OpError, name);
            return Err(format!("simulated failure of git {name}"));
        }
        Ok(s)
    }
}

impl Clock for Sim {
    fn now_unix_ms(&self) -> u64 {
        let s = self.state.borrow();
        let now = i128::from(s.wall_ms) + i128::from(s.mono) + s.wall_jump;
        u64::try_from(now.max(0)).unwrap_or(u64::MAX)
    }

    fn monotonic_ms(&self) -> u64 {
        let mut s = self.state.borrow_mut();
        s.mono += 1;
        s.mono
    }
}

impl FileSystem for Sim {
    fn current_dir(&self) -> Fallible<PathBuf> {
        Ok(self.op("current_dir")?.repo.clone())
    }

    fn read(&self, path: &Path, max_bytes: u64) -> Fallible<Vec<u8>> {
        match self.op("read")?.fs.get(path) {
            Some(Node::File(b)) if b.len() as u64 <= max_bytes => Ok(b.clone()),
            Some(Node::File(_)) => Err(format!("{} is too large", path.display())),
            _ => Err(format!("cannot open {}", path.display())),
        }
    }

    fn read_exact(&self, _path: &Path, len: usize) -> Fallible<Vec<u8>> {
        Ok(self.op("read_exact")?.rng.bytes(len))
    }

    fn exists(&self, path: &Path) -> Fallible<bool> {
        Ok(self.op("exists")?.fs.contains_key(path))
    }

    fn create_dir_all(&self, path: &Path) -> Fallible<()> {
        let mut s = self.op("create_dir_all")?;
        s.take_space()?;
        s.mkdirs(path)
    }

    fn remove_dir_all(&self, path: &Path) -> Fallible<()> {
        let gate = self.gate("remove_dir_all")?;
        let mut s = self.state.borrow_mut();
        if !s.is_dir(path) {
            return Err(format!("cannot remove {}", path.display()));
        }
        if gate.fault {
            s.hit(Fault::OpError, "remove_dir_all");
            s.remove_some(path);
            return Err(format!("simulated failure removing {}", path.display()));
        }
        s.remove_tree(path);
        Ok(())
    }

    fn remove_file(&self, path: &Path) -> Fallible<()> {
        let mut s = self.op("remove_file")?;
        match s.fs.get(path) {
            Some(Node::File(_)) => {
                s.fs.remove(path);
                Ok(())
            }
            _ => Err(format!("cannot remove {}", path.display())),
        }
    }

    fn rename(&self, from: &Path, to: &Path) -> Fallible<()> {
        let gate = self.gate("rename")?;
        let mut s = self.state.borrow_mut();
        if gate.fault {
            s.hit(Fault::RenameFails, "rename");
            return Err(format!("simulated failure renaming {}", from.display()));
        }
        s.rename_tree(from, to)
    }

    fn write_atomic(&self, path: &Path, bytes: &[u8], _private: bool) -> Fallible<()> {
        let gate = self.gate("write_atomic")?;
        let mut s = self.state.borrow_mut();
        let name = path.file_name().ok_or("no file name")?.to_string_lossy();
        let tmp = path.with_file_name(format!(".{name}.tmp-{}", s.run));
        s.parent_dir(path)?;
        if s.fs.contains_key(&tmp) {
            return Err(format!("{} exists", tmp.display()));
        }
        if gate.fault {
            // The temp file is left behind, as after a crash between the write and the rename.
            s.hit(Fault::PartialWrite, "write_atomic");
            let cut = s.rng.below(bytes.len() as u64 + 1) as usize;
            s.put_file(&tmp, bytes[..cut].to_vec())?;
            return Err(format!("simulated partial write of {}", tmp.display()));
        }
        s.take_space()?;
        s.put_file(path, bytes.to_vec())
    }

    /// The simulator does not model file modes.
    fn write_executable(&self, path: &Path, bytes: &[u8]) -> Fallible<()> {
        self.write_atomic(path, bytes, false)
    }

    fn append_line(&self, path: &Path, line: &str) -> Fallible<()> {
        let gate = self.gate("append_line")?;
        let mut s = self.state.borrow_mut();
        s.parent_dir(path)?;
        let mut text = match s.fs.get(path) {
            Some(Node::File(b)) => b.clone(),
            None => Vec::new(),
            Some(_) => return Err(format!("{} is not a file", path.display())),
        };
        let mut add = format!("{line}\n").into_bytes();
        let failed = gate.fault || s.take_space().is_err();
        if failed {
            s.hit(Fault::PartialWrite, "append_line");
            add.truncate(s.rng.below(add.len() as u64) as usize);
        }
        text.extend_from_slice(&add);
        s.fs.insert(path.to_path_buf(), Node::File(text));
        if failed {
            return Err(format!("simulated partial append to {}", path.display()));
        }
        Ok(())
    }

    fn list_dir(&self, path: &Path, max_entries: usize) -> Fallible<Vec<String>> {
        let s = self.op("list_dir")?;
        if !s.is_dir(path) {
            return Err(format!("cannot list {}", path.display()));
        }
        let names: Vec<String> =
            s.fs.keys()
                .filter(|k| k.parent() == Some(path))
                .filter_map(|k| k.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect();
        if names.len() > max_entries {
            return Err(format!("{} has too many entries", path.display()));
        }
        Ok(names)
    }

    fn sync(&self, path: &Path) -> Fallible<()> {
        if self.op("sync")?.fs.contains_key(path) {
            Ok(())
        } else {
            Err(format!("cannot fsync {}", path.display()))
        }
    }
}

fn line_count(bytes: &[u8]) -> usize {
    bytes.iter().filter(|b| **b == b'\n').count()
}

impl Git for Sim {
    fn repo_root(&self, cwd: &Path) -> Fallible<PathBuf> {
        let s = self.git_op("rev-parse --show-toplevel")?;
        if cwd.starts_with(&s.repo) {
            Ok(s.repo.clone())
        } else {
            Err(format!("{} is not inside a git repository", cwd.display()))
        }
    }

    fn resolve_commit(&self, _repo: &Path, rev: &str) -> Fallible<Option<String>> {
        let s = self.git_op("rev-parse")?;
        Ok(s.refs
            .get(rev)
            .cloned()
            .or_else(|| s.commits.contains_key(rev).then(|| rev.to_string())))
    }

    fn tree_of(&self, _repo: &Path, commit: &str) -> Fallible<String> {
        let s = self.git_op("rev-parse tree")?;
        Ok(s.commit(commit)?.tree.clone())
    }

    fn merge_base(&self, _repo: &Path, a: &str, b: &str) -> Fallible<Option<String>> {
        let s = self.git_op("merge-base")?;
        let ia = s.history.iter().position(|c| c == a);
        let ib = s.history.iter().position(|c| c == b);
        Ok(ia.zip(ib).map(|(x, y)| s.history[x.min(y)].clone()))
    }

    fn status(&self, path: &Path, include_untracked: bool) -> Fallible<Vec<u8>> {
        let s = self.git_op("status")?;
        if path == s.repo {
            let head = s.refs.get("HEAD").ok_or("no HEAD")?;
            return s.status_of(path, head, include_untracked);
        }
        let commit = s.worktrees.get(path).ok_or("not a working tree")?;
        s.status_of(path, commit, include_untracked)
    }

    fn worktree_add_detached(&self, _repo: &Path, path: &Path, commit: &str) -> Fallible<()> {
        self.state
            .borrow_mut()
            .worktrees_tried
            .push(path.to_path_buf());
        let gate = self.gate("worktree add")?;
        let mut s = self.state.borrow_mut();
        if gate.interrupt {
            return Err("git worktree add was killed by SIGINT".into());
        }
        let files = s.commit(commit)?.files.clone();
        if s.fs.contains_key(path) {
            return Err(format!("{} already exists", path.display()));
        }
        let partial = gate.fault;
        if partial {
            s.hit(Fault::WorktreeAddFails, "worktree add");
        }
        s.mkdirs(path)?;
        for (rel, bytes) in files {
            if partial && s.rng.chance(500) {
                return Err("simulated failure of git worktree add".into());
            }
            let file = path.join(rel);
            s.mkdirs(file.parent().ok_or("no parent")?)?;
            s.put_file(&file, bytes)?;
        }
        if partial {
            return Err("simulated failure of git worktree add".into());
        }
        s.worktrees.insert(path.to_path_buf(), commit.to_string());
        Ok(())
    }

    fn worktree_remove(&self, _repo: &Path, path: &Path) -> Fallible<()> {
        let gate = self.gate("worktree remove")?;
        let mut s = self.state.borrow_mut();
        if gate.interrupt {
            return Err("git worktree remove was killed by SIGINT".into());
        }
        if !s.worktrees.contains_key(path) {
            return Err(format!("{} is not a working tree", path.display()));
        }
        if gate.fault {
            s.hit(Fault::WorktreeRemoveFails, "worktree remove");
            s.remove_some(path);
            return Err("simulated failure of git worktree remove".into());
        }
        s.remove_tree(path);
        s.worktrees.remove(path);
        Ok(())
    }

    fn diff_numstat(&self, _repo: &Path, base: &str, head: &str) -> Fallible<Vec<u8>> {
        let s = self.git_op("diff")?;
        let (b, h) = (&s.commit(base)?.files, &s.commit(head)?.files);
        let mut paths: Vec<&String> = b
            .keys()
            .chain(h.keys())
            .filter(|p| !p.starts_with(".vibecheck/"))
            .collect();
        paths.sort();
        paths.dedup();
        let mut out = Vec::new();
        for p in paths {
            let (old, new) = (b.get(p), h.get(p));
            if old != new {
                let ins = new.map_or(0, |x| line_count(x));
                let del = old.map_or(0, |x| line_count(x));
                out.extend_from_slice(format!("{ins}\t{del}\t{p}\0").as_bytes());
            }
        }
        Ok(out)
    }

    fn remote_url(&self, _repo: &Path) -> Fallible<Option<String>> {
        Ok(self.git_op("config")?.remote.clone())
    }

    fn is_ignored(&self, repo: &Path, path: &Path) -> Fallible<bool> {
        self.git_op("check-ignore")?;
        Ok(path.starts_with(repo.join(".vibecheck")))
    }

    fn ls_tree(&self, _repo: &Path, commit: &str) -> Fallible<Vec<u8>> {
        let s = self.git_op("ls-tree")?;
        let mut out = Vec::new();
        for (path, bytes) in &s.commit(commit)?.files {
            let oid = &crate::digest::sha256_hex(bytes)[..40];
            out.extend_from_slice(format!("100644 blob {oid}\t{path}\0").as_bytes());
        }
        Ok(out)
    }

    fn read_file_at(
        &self,
        _repo: &Path,
        commit: &str,
        path: &str,
        max_bytes: u64,
    ) -> Fallible<Option<Vec<u8>>> {
        let s = self.git_op("cat-file")?;
        match s.commit(commit)?.files.get(path) {
            Some(b) if b.len() as u64 > max_bytes => Err(format!("{path} is too large")),
            other => Ok(other.cloned()),
        }
    }

    /// A new commit on HEAD with `dir`'s files added. Only `.vibecheck/`
    /// changes, so the attested tree is the parent's.
    fn commit_proof(&self, repo: &Path, dirs: &[PathBuf], _message: &str) -> Fallible<String> {
        let mut s = self.git_op("commit")?;
        if let Some(dir) = dirs
            .iter()
            .find(|d| !d.starts_with(repo.join(".vibecheck")))
        {
            return Err(format!("{} is outside .vibecheck/", dir.display()));
        }
        let head = s.refs.get("HEAD").cloned().ok_or("no HEAD")?;
        let parent = s.commit(&head)?.clone();
        let mut files = parent.files;
        for (path, node) in &s.fs {
            let rel = path.strip_prefix(repo).ok().and_then(Path::to_str);
            let inside = dirs.iter().any(|d| path.starts_with(d));
            if let (true, Some(rel), Node::File(bytes)) = (inside, rel, node) {
                files.insert(rel.to_string(), bytes.clone());
            }
        }
        let id = format!("{head}-proof");
        let commit = Commit {
            tree: parent.tree,
            files,
        };
        s.commits.insert(id.clone(), commit);
        s.history.push(id.clone());
        s.refs.insert("HEAD".into(), id.clone());
        Ok(id)
    }

    fn ls_dir_at(
        &self,
        _repo: &Path,
        commit: &str,
        dir: &str,
        max: usize,
    ) -> Fallible<Vec<String>> {
        let s = self.git_op("ls-tree")?;
        let prefix = format!("{}/", dir.trim_end_matches('/'));
        let mut names: Vec<String> = s
            .commit(commit)?
            .files
            .keys()
            .filter_map(|k| k.strip_prefix(&prefix))
            .filter_map(|rest| rest.split('/').next())
            .map(str::to_string)
            .collect();
        names.dedup();
        if names.len() > max {
            return Err(format!("{commit}:{dir} has too many entries"));
        }
        Ok(names)
    }

    fn commit_info(&self, _repo: &Path, commit: &str) -> Fallible<CommitInfo> {
        let s = self.git_op("log -1")?;
        s.commit(commit)?;
        Ok(sim_info(&s, commit))
    }

    fn log_first_parent(
        &self,
        _repo: &Path,
        tip: &str,
        stop: Option<&str>,
        max: usize,
    ) -> Fallible<Vec<CommitInfo>> {
        let s = self.git_op("log")?;
        let at = s
            .history
            .iter()
            .position(|c| c == tip)
            .ok_or("no such tip")?;
        let mut out = Vec::new();
        for id in s.history[..=at].iter().rev() {
            if Some(id.as_str()) == stop || out.len() == max {
                break;
            }
            out.push(sim_info(&s, id));
        }
        Ok(out)
    }

    fn rev_list_count(&self, _repo: &Path, from: &str, to: &str) -> Fallible<u64> {
        let s = self.git_op("rev-list")?;
        let pos = |c: &str| {
            s.history
                .iter()
                .position(|h| h == c)
                .ok_or("no such commit")
        };
        Ok(pos(to)?.saturating_sub(pos(from)?) as u64)
    }

    fn commits_touching(&self, _repo: &Path, path: &str, max: usize) -> Fallible<Vec<String>> {
        let s = self.git_op("log --all")?;
        let mut out = Vec::new();
        let mut before: Option<&Vec<u8>> = None;
        for id in &s.history {
            let now = s.commit(id)?.files.get(path);
            if now.is_some() && now != before {
                out.push(id.clone());
            }
            before = now;
        }
        out.reverse();
        out.truncate(max);
        Ok(out)
    }

    fn refs_under(&self, _repo: &Path, prefix: &str) -> Fallible<Vec<(String, String)>> {
        let s = self.git_op("for-each-ref")?;
        Ok(s.refs
            .iter()
            .filter(|(r, _)| r.starts_with(prefix))
            .map(|(r, c)| (r.clone(), c.clone()))
            .collect())
    }

    /// The simulated repo has no remote objects; fetching changes nothing.
    fn fetch_refs(&self, _repo: &Path, _remote: &str, _prefix: &str) -> Fallible<()> {
        self.git_op("fetch").map(drop)
    }
}

fn sim_info(s: &State, id: &str) -> CommitInfo {
    let n = s.history.iter().position(|c| c == id).unwrap_or(0) as u64;
    CommitInfo {
        id: id.to_string(),
        author: "sim".into(),
        committed_unix: 1_795_789_302 + n,
        subject: format!("commit {n}"),
    }
}

/// The simulated repo is never a jj repo; lookups only call this when
/// `.jj` exists.
impl Jj for Sim {
    fn snapshot(&self, _repo: &Path) -> Fallible<()> {
        Err("the simulator has no jj".into())
    }

    fn resolve(&self, _repo: &Path, _rev: &str) -> Fallible<Option<JjCommit>> {
        Err("the simulator has no jj".into())
    }

    fn earlier_versions(
        &self,
        _repo: &Path,
        _change_id: &str,
        _max: usize,
    ) -> Fallible<Vec<String>> {
        Err("the simulator has no jj".into())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Behaviour {
    Normal,
    Hang,
    Killed,
    SignalExit,
    LogLimit,
    DiskFullMidLog,
    EditsTree,
    Untracked,
}

const FAULTY: [Behaviour; 7] = [
    Behaviour::Hang,
    Behaviour::Killed,
    Behaviour::SignalExit,
    Behaviour::LogLimit,
    Behaviour::DiskFullMidLog,
    Behaviour::EditsTree,
    Behaviour::Untracked,
];

fn killed(signal: i32) -> RunOutcome {
    RunOutcome {
        exit_code: None,
        signal: Some(signal),
        timed_out: false,
        log_limit_exceeded: false,
    }
}

impl State {
    fn pick_behaviour(&mut self) -> Behaviour {
        if !self.faults_on || !self.rng.chance(300) {
            return Behaviour::Normal;
        }
        let b = FAULTY[self.rng.below(FAULTY.len() as u64) as usize];
        let fault = match b {
            Behaviour::Hang => Fault::Hang,
            Behaviour::Killed => Fault::Killed,
            Behaviour::SignalExit => Fault::SignalExit,
            Behaviour::LogLimit => Fault::LogLimit,
            Behaviour::DiskFullMidLog => Fault::DiskFullMidLog,
            Behaviour::EditsTree | Behaviour::Untracked => Fault::EditsTree,
            Behaviour::Normal => return b,
        };
        self.hit(fault, "run");
        b
    }

    /// A check that changes a tracked file (or adds an untracked one).
    fn touch_worktree(&mut self, cwd: &Path, tracked: bool) -> bool {
        if !tracked {
            return self
                .put_file(&cwd.join("build-output"), b"x".to_vec())
                .is_ok();
        }
        let Some(commit) = self.worktrees.get(cwd).cloned() else {
            return false;
        };
        let Some(rel) = self.commits[&commit].files.keys().next().cloned() else {
            return false;
        };
        let path = cwd.join(rel);
        match self.fs.get_mut(&path) {
            Some(Node::File(b)) => {
                b.extend_from_slice(b"edited by a check\n");
                true
            }
            _ => false,
        }
    }

    /// Runs a check to its end and returns how it ended and how long it took;
    /// the caller moves the clock.
    fn execute(&mut self, req: &RunRequest, b: Behaviour) -> (RunOutcome, u64) {
        let len = self.rng.below(300) as usize;
        let mut log = self.rng.bytes(len);
        let exit = if self.rng.chance(700) {
            0
        } else {
            self.rng.range(1, 3) as i32
        };
        let mut outcome = RunOutcome {
            exit_code: Some(exit),
            signal: None,
            timed_out: false,
            log_limit_exceeded: false,
        };
        // An old-code run of a new claim's test sometimes fails the way an
        // assertion does, so some seeds really show the change.
        if req.log_path.to_string_lossy().contains("/claims/before/") && self.rng.chance(600) {
            log.extend_from_slice(b"\nAssertionError: expected a link\n");
        }
        let mut duration = self.rng.range(0, req.timeout_ms.min(5000));
        let mut edited = false;
        match b {
            Behaviour::Normal => {}
            Behaviour::Hang => duration = req.timeout_ms,
            Behaviour::Killed => outcome = killed(9),
            Behaviour::SignalExit => outcome = killed([6, 11, 15][self.rng.below(3) as usize]),
            Behaviour::LogLimit => outcome.log_limit_exceeded = true,
            Behaviour::DiskFullMidLog => {
                log.truncate(self.rng.below(len as u64 + 1) as usize);
                self.disk_full = self.rng.range(1, 8);
            }
            // vibecheck's own commands (publishing the run log) never write files.
            Behaviour::EditsTree | Behaviour::Untracked if req.inherit_env => {}
            Behaviour::EditsTree => edited = self.touch_worktree(&req.cwd, true),
            Behaviour::Untracked => {
                self.touch_worktree(&req.cwd, false);
            }
        }
        if duration >= req.timeout_ms {
            outcome = RunOutcome {
                timed_out: true,
                ..killed(9)
            };
        }
        if outcome.log_limit_exceeded {
            outcome = RunOutcome {
                log_limit_exceeded: true,
                ..killed(9)
            };
        }
        self.fs
            .insert(req.log_path.clone(), Node::File(log.clone()));
        self.truths.push(Truth {
            run: self.run,
            log_path: req.log_path.clone(),
            outcome,
            log,
            edited_tree: edited,
            started: self.mono,
            ended: self.mono + duration,
        });
        (outcome, duration)
    }
}

impl Sim {
    /// The checks `run` and `start` share before a command runs.
    fn begin(&self, op: &str, request: &RunRequest) -> Fallible<RefMut<'_, State>> {
        let gate = self.gate(op)?;
        let mut s = self.state.borrow_mut();
        if gate.interrupt || s.interrupted {
            return Err("interrupted; the check's process group was killed".into());
        }
        if gate.fault {
            s.hit(Fault::OpError, op);
            return Err("cannot start /bin/sh".into());
        }
        if s.fs.contains_key(&request.log_path) {
            return Err(format!("{} exists", request.log_path.display()));
        }
        s.parent_dir(&request.log_path)?;
        s.take_space()?;
        Ok(s)
    }
}

const TRUE_ZERO: RunOutcome = RunOutcome {
    exit_code: Some(0),
    signal: None,
    timed_out: false,
    log_limit_exceeded: false,
};

impl ProcessRunner for Sim {
    fn run(&self, request: &RunRequest) -> Fallible<RunOutcome> {
        let mut s = self.begin("run", request)?;
        let behaviour = s.pick_behaviour();
        let (outcome, duration) = s.execute(request, behaviour);
        s.mono += duration;
        Ok(if s.lie { TRUE_ZERO } else { outcome })
    }

    /// The check's whole effect (its log, a tree edit) happens now; only how
    /// it ended waits for `wait_any`, at its end time.
    fn start(&self, request: &RunRequest) -> Fallible<Job> {
        let mut s = self.begin("start", request)?;
        let behaviour = s.pick_behaviour();
        let (outcome, duration) = s.execute(request, behaviour);
        let job = s.next_job;
        s.next_job += 1;
        let end = s.mono + duration;
        s.jobs.push((job, end, outcome));
        Ok(job)
    }

    /// Usually the check that ends first; with faults on, sometimes any of
    /// them, so the order checks end in varies.
    fn wait_any(&self) -> Fallible<(Job, RunOutcome)> {
        let gate = self.gate("wait_any")?;
        let mut s = self.state.borrow_mut();
        if gate.interrupt || s.interrupted {
            s.jobs.clear();
            return Err("interrupted; every check's process group was killed".into());
        }
        if s.jobs.is_empty() {
            return Err("no check is running".into());
        }
        let n = s.jobs.len() as u64;
        let at = if s.faults_on && s.rng.chance(300) {
            s.rng.below(n) as usize
        } else {
            (0..s.jobs.len()).min_by_key(|&i| s.jobs[i].1).unwrap_or(0)
        };
        let (job, end, outcome) = s.jobs.remove(at);
        s.mono = s.mono.max(end);
        Ok((job, if s.lie { TRUE_ZERO } else { outcome }))
    }

    fn stop_all(&self) {
        self.state.borrow_mut().jobs.clear();
    }

    fn interrupted(&self) -> bool {
        self.state.borrow().interrupted
    }

    fn env_var(&self, name: &str) -> Option<String> {
        self.state.borrow().env.get(name).cloned()
    }

    fn env_vars(&self) -> Vec<(String, String)> {
        let s = self.state.borrow();
        s.env.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    fn stderr_line(&self, line: &str) {
        let mut s = self.state.borrow_mut();
        if !s.crashed {
            s.stderr.push(line.to_string());
        }
    }
}
