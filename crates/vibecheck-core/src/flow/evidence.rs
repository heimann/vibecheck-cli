//! Finding and re-checking every run of one exact tree, wherever its bundle
//! lives, for the lookup commands. Nothing here trusts a record: a run counts
//! only when its bundle passes the same checks `validate` makes, on this
//! machine, now.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::bundle::{succeeded, Attestation, Verdict, BUNDLE_FILE};
use crate::config::{self, RunsTarget, CONFIG_FILE};
use crate::digest::sha256_hex;
use crate::flow::results::RESULTS_REF_PREFIX;
use crate::flow::runs::RUNS_FILE;
use crate::flow::{internal, Stop};
use crate::keys::{Signer, Trust, TrustedKey};
use crate::limits::{
    MAX_BUNDLE_BYTES, MAX_CONFIG_BYTES, MAX_LOG_READ_BYTES, MAX_RUNS_FILES, MAX_RUNS_LOG_BYTES,
    MAX_RUNS_PER_COMMIT, MAX_TREE_ALIASES,
};
use crate::traits::World;
use crate::validate::{check_authentic, check_bundle};

pub const OUT_DIR: &str = ".vibecheck/out";
/// Where the publish script keeps its copy of the runs branch.
const RUNS_REF: &str = "refs/vibecheck/runs";

/// The one headline a lookup gives. Only `Proven` exits 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Proven,
    Failed,
    Recorded,
    NotRun,
    CantTell,
}

pub const EXIT_NOT_RUN: i32 = 5;
pub const EXIT_RECORDED: i32 = 6;
pub const EXIT_CANT_TELL: i32 = 7;

impl State {
    pub fn code(self) -> i32 {
        match self {
            State::Proven => 0,
            State::Failed => 1,
            State::NotRun => EXIT_NOT_RUN,
            State::Recorded => EXIT_RECORDED,
            State::CantTell => EXIT_CANT_TELL,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            State::Proven => "proven_here",
            State::Failed => "failed",
            State::Recorded => "recorded_not_checked",
            State::NotRun => "not_run",
            State::CantTell => "cant_tell",
        }
    }

    /// The screen marker that colours a line with this state.
    pub fn marker(self) -> &'static str {
        match self {
            State::Proven => "[+]",
            State::Failed => "[X]",
            State::Recorded => "[!]",
            State::NotRun => "[ ]",
            State::CantTell => "[?]",
        }
    }

    pub fn headline(self) -> &'static str {
        match self {
            State::Proven => "PASSED",
            State::Failed => "FAILED",
            State::Recorded => "RECORDED, NOT CHECKED",
            State::NotRun => "NOT RUN",
            State::CantTell => "CAN'T TELL",
        }
    }
}

/// Where a bundle and its logs were read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Loc {
    Disk(PathBuf),
    /// A directory inside a commit's tree; `""` is the root.
    Git {
        commit: String,
        dir: String,
    },
}

/// A run whose bundle passed every check, against this tree.
#[derive(Debug, Clone)]
pub struct Run {
    pub bundle: Attestation,
    /// The bundle's exact file bytes, which a ledger receipt countersigns.
    pub bytes: Vec<u8>,
    pub signer: Signer,
    /// The signed-in session the bundle carries, if any.
    pub session: Option<RunSession>,
    pub source: String,
    pub loc: Loc,
}

/// A bundle's `session` block, which `check_bundle` has already checked
/// against the bundle itself. `checked` only when the ledger that issued it
/// is pinned here; otherwise the statement is the ledger's word, unchecked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSession {
    pub id: String,
    pub kind: String,
    pub team: String,
    pub account: Option<String>,
    pub checked: bool,
}

fn run_session(bytes: &[u8], producer_key_id: &str, pinned: &[TrustedKey]) -> Option<RunSession> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let s = crate::session::check_block(&value, producer_key_id)
        .ok()??
        .statement;
    Some(RunSession {
        checked: crate::session::verified(&value, producer_key_id, pinned).is_some(),
        id: s.session_id,
        kind: s.kind,
        team: s.team,
        account: s.account,
    })
}

/// Evidence that exists but fails its own checks, or a run that is not
/// evidence at all (made with uncommitted changes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub source: String,
    pub why: String,
}

/// One line of a run log about this code: a short record, never evidence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub result: String,
    pub finished_at: String,
    pub session: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct Findings {
    pub commit: String,
    pub tree: String,
    /// Oldest first, by when each run finished.
    pub runs: Vec<Run>,
    pub cant_tell: Vec<Problem>,
    pub ignored: Vec<Problem>,
    pub records: Vec<Record>,
    pub notes: Vec<String>,
    /// Older commits with the same attested tree (proof commits sit on top
    /// of the commit they prove), newest first.
    pub same_code: Vec<String>,
}

impl Findings {
    /// Evidence that fails its checks outweighs a valid run that passed: when
    /// in doubt, do not say proven. It never hides a failure: when the newest
    /// valid run failed, this code failed, and the bad copy is still listed.
    /// A short record alone is never more than recorded.
    pub fn state(&self) -> State {
        match self.runs.last() {
            Some(run) if run.bundle.result != Verdict::Pass => State::Failed,
            _ if !self.cant_tell.is_empty() => State::CantTell,
            Some(_) => State::Proven,
            None if !self.records.is_empty() => State::Recorded,
            None => State::NotRun,
        }
    }

    pub fn latest(&self) -> Option<&Run> {
        self.runs.last()
    }

    /// True when some check's result differs between runs on this exact
    /// code, or a check ran in one run and not in another: a check may be
    /// flaky. Runs that differ only in the claim rule are not flaky.
    pub fn flaky(&self) -> bool {
        matches!(self.disagreement(), Some(Disagreement::Checks(_)))
    }

    /// How runs on this exact code disagree, if one passed and one failed.
    pub fn disagreement(&self) -> Option<Disagreement> {
        let pass = self.runs.iter().any(|r| r.bundle.result == Verdict::Pass);
        let fail = self.runs.iter().any(|r| r.bundle.result == Verdict::Fail);
        if !(pass && fail) {
            return None;
        }
        // Each run's setup steps, checks and claim tests, by name: ok or not.
        let results: Vec<Vec<(String, bool)>> =
            self.runs.iter().map(|r| step_results(&r.bundle)).collect();
        let mut ids: Vec<&String> = results.iter().flatten().map(|(id, _)| id).collect();
        ids.sort();
        ids.dedup();
        let differ: Vec<String> = ids
            .into_iter()
            .filter(|id| {
                let seen: Vec<Option<bool>> = results
                    .iter()
                    .map(|run| run.iter().find(|(i, _)| i == *id).map(|(_, ok)| *ok))
                    .collect();
                // Missing from one run never counts as agreeing.
                seen.iter().any(Option::is_none) || seen.windows(2).any(|p| p[0] != p[1])
            })
            .cloned()
            .collect();
        if !differ.is_empty() {
            return Some(Disagreement::Checks(differ));
        }
        let reasons = self
            .runs
            .iter()
            .map(|r| {
                (
                    r.bundle.result,
                    r.bundle.finished_at.clone(),
                    r.bundle.claims.as_ref().and_then(|c| c.reason.clone()),
                )
            })
            .collect();
        Some(Disagreement::ClaimRule(reasons))
    }
}

/// Every step a run recorded, by a name unique within the run: setup steps
/// and checks by id, claim tests by claim id and which code they ran on.
fn step_results(b: &Attestation) -> Vec<(String, bool)> {
    let mut out: Vec<(String, bool)> = b
        .setup
        .iter()
        .chain(&b.checks)
        .map(|s| (s.id.clone(), succeeded(s)))
        .collect();
    if let Some(c) = &b.claims {
        for n in &c.new {
            out.push((
                format!("claim {} on the old code", n.id),
                succeeded(&n.before),
            ));
            out.push((format!("claim {}", n.id), succeeded(&n.after)));
        }
        for k in &c.kept {
            out.push((format!("claim {}", k.id), succeeded(&k.after)));
        }
    }
    out
}

/// How runs on the same code that passed and failed differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Disagreement {
    /// These checks, setup steps or claim tests had different results, or
    /// ran in only some of the runs.
    Checks(Vec<String>),
    /// Every check and claim test had the same result; the runs differ only
    /// in the claim rule, such as one giving a reason for having no claim.
    /// Each run's result, when it finished, and the reason it gave.
    ClaimRule(Vec<(Verdict, String, Option<String>)>),
}

/// How far a lookup reaches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach {
    /// Also fetch this commit's full results from the configured remote.
    Fetch,
    Local,
}

/// Everything lookups share: the repo, who is trusted, and where runs go.
pub struct Context {
    pub repo: PathBuf,
    pub trust: Trust,
    pub runs_target: Option<RunsTarget>,
    /// Pinned ledger keys, to check a run's session. An unreadable file
    /// pins nothing, so no session counts as checked.
    pub ledger: Vec<TrustedKey>,
}

pub fn context(w: &World, repo: &Path, trust: Trust) -> Context {
    // The checkout's own config says where runs are published. A broken
    // config only means nothing is fetched; lookups do not need it.
    let file = repo.join(CONFIG_FILE);
    let runs_target =
        w.fs.read(&file, MAX_CONFIG_BYTES)
            .ok()
            .and_then(|b| config::parse(&b).ok())
            .and_then(|c| c.runs);
    Context {
        repo: repo.to_path_buf(),
        trust,
        runs_target,
        ledger: crate::flow::submit::load_ledger_keys(w, &[]).unwrap_or_default(),
    }
}

/// Finds and re-checks every run of `commit`'s tree.
pub fn gather(w: &World, cx: &Context, commit: &str, reach: Reach) -> Result<Findings, Stop> {
    let tree = w.git.tree_of(&cx.repo, commit).map_err(internal)?;
    let mut f = Findings {
        commit: commit.to_string(),
        tree: tree.clone(),
        runs: Vec::new(),
        cant_tell: Vec::new(),
        ignored: Vec::new(),
        records: Vec::new(),
        notes: Vec::new(),
        same_code: Vec::new(),
    };
    let aliases = aliases(w, cx, commit, &tree)?;
    f.same_code = aliases[1..].to_vec();
    if reach == Reach::Fetch {
        fetch_results(w, cx, &aliases, &mut f);
    }
    let mut seen: Vec<String> = Vec::new();
    for alias in &aliases {
        from_disk(w, cx, alias, &mut f, &mut seen)?;
        from_history(w, cx, commit, alias, &mut f, &mut seen)?;
        from_results_refs(w, cx, alias, &mut f, &mut seen)?;
    }
    f.runs
        .sort_by(|a, b| a.bundle.finished_at.cmp(&b.bundle.finished_at));
    f.records = records(w, cx, &aliases, &tree, &mut f.notes)?;
    Ok(f)
}

/// `commit`, then each first parent with the same attested tree: proof
/// commits change only `.vibecheck/`, so a run of the commit before one is a
/// run of this code too.
fn aliases(w: &World, cx: &Context, commit: &str, tree: &str) -> Result<Vec<String>, Stop> {
    let log = w
        .git
        .log_first_parent(&cx.repo, commit, None, MAX_TREE_ALIASES)
        .map_err(internal)?;
    let mut out = vec![commit.to_string()];
    for c in log.iter().skip(1) {
        if w.git.tree_of(&cx.repo, &c.id).map_err(internal)? != tree {
            break;
        }
        out.push(c.id.clone());
    }
    Ok(out)
}

fn fetch_results(w: &World, cx: &Context, aliases: &[String], f: &mut Findings) {
    let Some(target) = cx.runs_target.as_ref().filter(|t| t.full_results) else {
        return;
    };
    for alias in aliases {
        let prefix = format!("{RESULTS_REF_PREFIX}/{alias}");
        if let Err(e) = w.git.fetch_refs(&cx.repo, &target.remote, &prefix) {
            f.notes.push(format!(
                "could not fetch full results from {}, so a run made elsewhere may be missing: {e}",
                target.remote
            ));
            return;
        }
    }
}

fn from_disk(
    w: &World,
    cx: &Context,
    alias: &str,
    f: &mut Findings,
    seen: &mut Vec<String>,
) -> Result<(), Stop> {
    let dir = cx.repo.join(OUT_DIR).join(alias);
    let file = dir.join(BUNDLE_FILE);
    if !w.fs.exists(&file).map_err(internal)? {
        return Ok(());
    }
    let source = format!("{OUT_DIR}/{alias} in this checkout");
    match w.fs.read(&file, MAX_BUNDLE_BYTES) {
        Ok(bytes) => consider(w, cx, &bytes, Loc::Disk(dir), source, f, seen),
        Err(e) => {
            f.cant_tell.push(Problem { source, why: e });
            Ok(())
        }
    }
}

/// Every version of `.vibecheck/out/<alias>/` ever committed on any ref, and
/// the one in `commit` itself, which may be on no ref.
fn from_history(
    w: &World,
    cx: &Context,
    commit: &str,
    alias: &str,
    f: &mut Findings,
    seen: &mut Vec<String>,
) -> Result<(), Stop> {
    let dir = format!("{OUT_DIR}/{alias}");
    let path = format!("{dir}/{BUNDLE_FILE}");
    let mut commits = w
        .git
        .commits_touching(&cx.repo, &path, MAX_RUNS_PER_COMMIT)
        .map_err(internal)?;
    if !commits.iter().any(|c| c == commit) {
        commits.push(commit.to_string());
    }
    for c in commits {
        let source = format!("{dir} in commit {}", short(&c));
        match w.git.read_file_at(&cx.repo, &c, &path, MAX_BUNDLE_BYTES) {
            Ok(Some(bytes)) => {
                let loc = Loc::Git {
                    commit: c.clone(),
                    dir: dir.clone(),
                };
                consider(w, cx, &bytes, loc, source, f, seen)?;
            }
            Ok(None) => {}
            Err(e) => f.cant_tell.push(Problem { source, why: e }),
        }
    }
    Ok(())
}

fn from_results_refs(
    w: &World,
    cx: &Context,
    alias: &str,
    f: &mut Findings,
    seen: &mut Vec<String>,
) -> Result<(), Stop> {
    let prefix = format!("{RESULTS_REF_PREFIX}/{alias}/");
    let refs = w.git.refs_under(&cx.repo, &prefix).map_err(internal)?;
    for (name, c) in refs.iter().take(MAX_RUNS_PER_COMMIT) {
        let source = name.clone();
        match w
            .git
            .read_file_at(&cx.repo, c, BUNDLE_FILE, MAX_BUNDLE_BYTES)
        {
            Ok(Some(bytes)) => {
                let loc = Loc::Git {
                    commit: c.clone(),
                    dir: String::new(),
                };
                consider(w, cx, &bytes, loc, source, f, seen)?;
            }
            Ok(None) => f.cant_tell.push(Problem {
                source,
                why: format!("has no {BUNDLE_FILE}"),
            }),
            Err(e) => f.cant_tell.push(Problem { source, why: e }),
        }
    }
    Ok(())
}

/// Sorts one bundle into a run, a problem, or nothing (it is about other
/// code). Identical bundles found in several places count once.
fn consider(
    w: &World,
    cx: &Context,
    bytes: &[u8],
    loc: Loc,
    source: String,
    f: &mut Findings,
    seen: &mut Vec<String>,
) -> Result<(), Stop> {
    // Only copies that pass count once; every copy that fails is reported,
    // since one bad copy says nothing about another.
    let digest = sha256_hex(bytes);
    if seen.contains(&digest) {
        return Ok(());
    }
    let bundle = match check_bundle(bytes, &cx.trust) {
        Ok(b) => b,
        Err(why) => {
            match check_authentic(bytes, &cx.trust) {
                // Authentic, but made with uncommitted changes: it says
                // nothing about any commit, so it is set aside, not doubted.
                Ok(b) if b.environment.dirty => f.ignored.push(Problem { source, why }),
                _ => f.cant_tell.push(Problem { source, why }),
            }
            return Ok(());
        }
    };
    if bundle.subject.tree_hash != f.tree {
        f.cant_tell.push(Problem {
            source,
            why: format!(
                "attests tree {}, but this code has tree {}",
                bundle.subject.tree_hash, f.tree
            ),
        });
        return Ok(());
    }
    if let Err(why) = check_logs(w, cx, &loc, &bundle) {
        f.cant_tell.push(Problem { source, why });
        return Ok(());
    }
    seen.push(digest);
    let signer = cx.trust.signer(&bundle.signature.key_id);
    let session = run_session(bytes, &bundle.signature.key_id, &cx.ledger);
    f.runs.push(Run {
        bundle,
        bytes: bytes.to_vec(),
        signer,
        session,
        source,
        loc,
    });
    Ok(())
}

pub fn read_log(w: &World, cx: &Context, loc: &Loc, log_path: &str) -> Result<Vec<u8>, String> {
    match loc {
        Loc::Disk(dir) => w.fs.read(&dir.join(log_path), MAX_LOG_READ_BYTES),
        Loc::Git { commit, dir } => {
            let path = if dir.is_empty() {
                log_path.to_string()
            } else {
                format!("{dir}/{log_path}")
            };
            w.git
                .read_file_at(&cx.repo, commit, &path, MAX_LOG_READ_BYTES)?
                .ok_or_else(|| format!("log {log_path} is missing"))
        }
    }
}

/// Invariant 2, wherever the bundle lives.
pub fn check_logs(w: &World, cx: &Context, loc: &Loc, bundle: &Attestation) -> Result<(), String> {
    for step in bundle.all_steps() {
        let log = read_log(w, cx, loc, &step.log_path)?;
        if sha256_hex(&log) != step.log_sha256 {
            return Err(format!(
                "log {} does not match its hash in the bundle",
                step.log_path
            ));
        }
    }
    Ok(())
}

/// Run-log lines about this code, from this checkout and from the published
/// runs branch. Dirty runs are left out: they are about no commit.
fn records(
    w: &World,
    cx: &Context,
    aliases: &[String],
    tree: &str,
    notes: &mut Vec<String>,
) -> Result<Vec<Record>, Stop> {
    let mut out = Vec::new();
    let local = cx.repo.join(".vibecheck").join(RUNS_FILE);
    if w.fs.exists(&local).map_err(internal)? {
        match w.fs.read(&local, MAX_RUNS_LOG_BYTES) {
            Ok(b) => scan_runs(&b, aliases, tree, ".vibecheck/runs.jsonl", &mut out),
            Err(e) => notes.push(format!("could not read .vibecheck/runs.jsonl: {e}")),
        }
    }
    let Some(branch) = w.git.resolve_commit(&cx.repo, RUNS_REF).map_err(internal)? else {
        return Ok(out);
    };
    let names = w
        .git
        .ls_dir_at(&cx.repo, &branch, "runs", MAX_RUNS_FILES)
        .map_err(internal)?;
    for name in names {
        let path = format!("runs/{name}");
        match w
            .git
            .read_file_at(&cx.repo, &branch, &path, MAX_RUNS_LOG_BYTES)
        {
            Ok(Some(b)) => scan_runs(&b, aliases, tree, &format!("runs branch {path}"), &mut out),
            Ok(None) => {}
            Err(e) => notes.push(format!("could not read runs branch {path}: {e}")),
        }
    }
    out.sort_by(|a, b| a.finished_at.cmp(&b.finished_at));
    out.dedup_by(|a, b| a.finished_at == b.finished_at && a.result == b.result);
    Ok(out)
}

fn scan_runs(bytes: &[u8], aliases: &[String], tree: &str, source: &str, out: &mut Vec<Record>) {
    for line in String::from_utf8_lossy(bytes).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let head = v["head_commit"].as_str().unwrap_or("");
        let about = v["tree_hash"].as_str() == Some(tree) || aliases.iter().any(|a| a == head);
        if !about || v["dirty"].as_bool() != Some(false) {
            continue;
        }
        out.push(Record {
            result: v["result"].as_str().unwrap_or("unknown").to_string(),
            finished_at: v["finished_at"].as_str().unwrap_or("").to_string(),
            session: v["session"].as_str().map(str::to_string),
            source: source.to_string(),
        });
    }
}

pub fn short(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

/// Fetches every commit's full results at once, for views that look up many.
pub fn fetch_all(w: &World, cx: &Context) -> Option<String> {
    let target = cx.runs_target.as_ref().filter(|t| t.full_results)?;
    w.git
        .fetch_refs(&cx.repo, &target.remote, RESULTS_REF_PREFIX)
        .err()
        .map(|e| {
            format!(
                "could not fetch full results from {}, so runs made elsewhere may be missing: {e}",
                target.remote
            )
        })
}
