//! `vibecheck verify`: run the checks in a clean worktree and write a signed bundle.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::Value;

use ed25519_dalek::SigningKey;

use crate::bundle::{
    compute_verdict, file_bytes_with, signing_bytes, Agent, Attestation, Change, ClaimsRecord,
    Environment, KeptRecord, NewRecord, Origin, RemovedRecord, Rerun, Signature, SkippedCheck,
    StepRecord, Subject, UntestedRecord, Verdict, BUNDLE_FILE, PENDING_FILE, REPLACED_FILE, SCHEMA,
    SIGNATURE_ALG,
};
use crate::change::parse_numstat;
use crate::claims::{
    self, after_log_path, base_setup_id, base_setup_log_path, before_log_path, deps_sha256,
    old_test_log_path, origin_before_log_path, origin_setup_id, origin_setup_log_path,
    parse_ls_tree, Claim as Promise, Comparison, Strength, TreeEntry, CLAIMS_FILE as PROMISES_FILE,
};
use crate::config::{self, Config, RunsTarget, Step, CONFIG_FILE};
use crate::digest::sha256_hex;
use crate::evidence::{self, Outcome, RawRecord, RECORD_FILE};
use crate::flow::records::EVIDENCE_DIR;
use crate::flow::show::summary;
use crate::flow::{
    absolute, cache_dir, ensure_signing_key, internal, random_suffix, stopped, Exit, Stop,
    EXIT_FAIL, EXIT_PASS,
};
use crate::flow::{evidence as evidence_flow, global_settings, records, results, runs};
use crate::keys::{encode_public_key, key_id, sign};
use crate::limits::{
    MAX_BUNDLES_READ, MAX_BUNDLE_BYTES, MAX_CLAIMS_BYTES, MAX_CONFIG_BYTES, MAX_ENV_VALUE_BYTES,
    MAX_LOGS_PER_RECORD, MAX_LOG_BYTES, MAX_LOG_READ_BYTES, MAX_MATCHED_LINE_BYTES,
    MAX_PROMISE_COPY_BYTES, MAX_PROMISE_FILE_BYTES, MAX_REASON_BYTES, MAX_RECORD_BYTES,
    MAX_RUN_SECS, MAX_SESSION_BYTES, MAX_TOOLS, MAX_TOOL_VERSION_BYTES, MAX_TOUCHED_LISTED,
};
use crate::screen::{screen, Style};
use crate::time::rfc3339_utc;
use crate::traits::{Job, RunOutcome, RunRequest, SeenProcess, World};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyArgs {
    pub base: String,
    pub head: String,
    pub out: Option<PathBuf>,
    pub session: Option<String>,
    pub keep_worktree: bool,
    pub allow_dirty: bool,
    /// Why this change has nothing to show, when it adds no promise.
    pub nothing_to_show: Option<String>,
    /// How human-facing output looks; decided by the shell.
    pub style: Style,
    pub platform: String,
    pub version: String,
    /// `head` is jj's working-copy commit, just recorded from the files on
    /// disk, so the checkout cannot have unsaved edits. Git sees jj's edits
    /// as uncommitted, and HEAD is not a branch to commit the proof on.
    pub jj: bool,
}

/// Everything resolved before the worktree exists.
struct Plan {
    repo: PathBuf,
    head: String,
    tree: String,
    base: String,
    dirty: bool,
    out_dir: PathBuf,
    /// Where the bundle is assembled, beside `out_dir` so the move is a rename.
    staging: PathBuf,
    /// Where a previous bundle for this head goes while it is replaced.
    trash: PathBuf,
    key: SigningKey,
    session: Option<String>,
    /// The agent's signed-in session (`vibecheck login`), if any.
    signed_in: Option<crate::session::SignedIn>,
    reason: Option<String>,
    suffix: String,
    started_at: String,
    started_mono: u64,
    /// Monotonic time by which the whole run must end (`MAX_RUN_SECS`).
    deadline_mono: u64,
}

impl Plan {
    fn signer(&self) -> records::Signer<'_> {
        records::Signer {
            key: &self.key,
            session: self.signed_in.as_ref(),
        }
    }
}

pub fn run(w: &World, args: &VerifyArgs) -> Exit {
    match verify(w, args) {
        Ok(exit) => exit,
        // A git call or check killed by the interrupt reports as the interrupt.
        Err(_) if w.proc.interrupted() => stopped(w, &Stop::Interrupted),
        Err(stop) => stopped(w, &stop),
    }
}

/// Stops the run if vibecheck was interrupted. Called between steps; after
/// the bundle is published, interrupts no longer stop anything.
fn checkpoint(w: &World) -> Result<(), Stop> {
    if w.proc.interrupted() {
        return Err(Stop::Interrupted);
    }
    Ok(())
}

fn verify(w: &World, args: &VerifyArgs) -> Result<Exit, Stop> {
    let plan = plan(w, args)?;
    checkpoint(w)?;
    // Beside the cache store, so caches move in and out with a rename.
    let worktree = cache_dir(w)?.join("worktrees").join(format!(
        "vibecheck-{}-{}",
        &plan.head[..12],
        plan.suffix
    ));
    // Reported before it exists, so a crash at any later point still leaves
    // its path on record (invariant 5).
    w.proc.stderr_line(&format!(
        "vibecheck: checking {} on a clean copy in {}",
        &plan.head[..12],
        worktree.display()
    ));
    if let Err(e) = w
        .git
        .worktree_add_detached(&plan.repo, &worktree, &plan.head)
    {
        // git may have left a half-made worktree; remove it, or say where it is.
        let removed = w.git.worktree_remove(&plan.repo, &worktree).is_ok()
            || !w.fs.exists(&worktree).unwrap_or(true);
        let left = if removed {
            String::new()
        } else {
            format!("; it may be left at {}", worktree.display())
        };
        return Err(Stop::Internal(format!(
            "cannot create the worktree: {e}{left}"
        )));
    }
    let outcome = run_in_worktree(w, args, &plan, &worktree);
    finish_worktree(w, &plan, &worktree, args.keep_worktree);
    let (bundle, runs_target) = outcome?;
    // A dirty bundle is rejected anyway, and a custom --out is the user's.
    // Before the record is committed, which moves the branch past the change.
    let again = shown_again(w, &plan, &bundle);
    if args.out.is_none() && !plan.dirty && !args.jj {
        let mut dirs = vec![plan.out_dir.clone()];
        match records::write(w, &plan.repo, &plan.out_dir, &bundle, &plan.signer(), &plan.suffix) {
            Ok(written) => dirs.extend(written),
            Err(e) => w.proc.stderr_line(&format!(
                "vibecheck: warning: evidence records not written; the bundle holds the same runs: {e}"
            )),
        }
        commit_proof(w, &plan, &bundle, &dirs);
    }
    // After the bundle, so publishing can never change it or the exit code.
    if let Some(target) = runs_target {
        match runs::publish(w, &plan.repo, &target, &plan.suffix) {
            Ok(place) => w
                .proc
                .stderr_line(&format!("vibecheck: run log published to {place}")),
            Err(e) => w.proc.stderr_line(&format!(
                "vibecheck: warning: run log not published; the next run publishes it: {}",
                e.message()
            )),
        }
        if target.full_results {
            publish_results(w, &plan, &target, &bundle);
        }
    }
    let code = if bundle.result == Verdict::Pass {
        EXIT_PASS
    } else {
        EXIT_FAIL
    };
    // Invariant 4: the exit code agrees with the bundle's result.
    assert!((code == EXIT_PASS) == (bundle.result == Verdict::Pass));
    let text = summary(&bundle, None, &again);
    let stdout = screen(args.style, &text);
    Ok(Exit { code, stdout })
}

/// The run's new claims that main already has: the run compared with a base
/// from before they existed to show them again. Main is `origin/main` or
/// `main` where it is between the base and the change; when the change is
/// main's own tip, the commit before it. Only the screen's wording reads
/// this, never the result.
fn shown_again(w: &World, plan: &Plan, bundle: &Attestation) -> Vec<String> {
    let Some(c) = &bundle.claims else {
        return Vec::new();
    };
    let at = |rev: &str| w.git.resolve_commit(&plan.repo, rev).ok().flatten();
    let between = |tip: &str| {
        let mb = |a: &str, b: &str| w.git.merge_base(&plan.repo, a, b).ok().flatten();
        tip != plan.base
            && mb(&plan.base, tip).as_deref() == Some(plan.base.as_str())
            && mb(tip, &plan.head).as_deref() == Some(tip)
    };
    let mut mains = Vec::new();
    for rev in ["refs/remotes/origin/main", "main"] {
        match at(rev) {
            Some(tip) if tip == plan.head => mains.extend(at(&format!("{}~1", plan.head))),
            Some(tip) => mains.push(tip),
            None => {}
        }
    }
    let mut ids = Vec::new();
    for tip in mains.iter().filter(|t| between(t)) {
        let Ok(Some(bytes)) = w
            .git
            .read_file_at(&plan.repo, tip, PROMISES_FILE, MAX_CLAIMS_BYTES)
        else {
            continue;
        };
        for p in claims::parse(&bytes).unwrap_or_default() {
            if c.new.iter().any(|n| n.id == p.id) && !ids.contains(&p.id) {
                ids.push(p.id);
            }
        }
    }
    ids
}

fn plan(w: &World, args: &VerifyArgs) -> Result<Plan, Stop> {
    let started_at = timestamp(w)?;
    let started_mono = w.clock.monotonic_ms();
    let cwd = w.fs.current_dir().map_err(internal)?;
    let repo = w.git.repo_root(&cwd).map_err(Stop::Usage)?;
    let head = resolve(w, &repo, &args.head, "--head")?;
    let base_tip = resolve(w, &repo, &args.base, "--base")?;
    let base = w
        .git
        .merge_base(&repo, &base_tip, &head)
        .map_err(internal)?
        .ok_or_else(|| {
            Stop::Usage(format!(
                "{} and {} have no merge-base",
                args.base, args.head
            ))
        })?;
    let tree = w.git.tree_of(&repo, &head).map_err(internal)?;
    let status = if args.jj {
        Vec::new()
    } else {
        w.git.status(&repo, true).map_err(internal)?
    };
    let dirty = !status.is_empty();
    if dirty && !args.allow_dirty {
        return Err(Stop::Dirty(format!(
            "there are uncommitted changes; commit them first (--allow-dirty runs anyway, \
             but that run's record never counts):\n{}",
            changed_paths(&status)
        )));
    }
    let suffix = random_suffix(w)?;
    let out_dir = out_dir(args, &cwd, &repo, &head)?;
    let parent = out_dir
        .parent()
        .ok_or_else(|| Stop::Usage("--out must not be the filesystem root".into()))?;
    let staging = parent.join(format!(".vibecheck-staging-{suffix}"));
    let trash = parent.join(format!(".vibecheck-trash-{suffix}"));
    for path in [&out_dir, &staging, &trash] {
        ensure_ignored(w, &repo, path)?;
    }
    let (key, note) = ensure_signing_key(w)?;
    if let Some(note) = note {
        w.proc
            .stderr_line(&format!("vibecheck: {}", note.trim_end()));
    }
    let session = session(w, args)?;
    let signed_in = crate::flow::login::current_session(w, &started_at)?
        .filter(|(st, _)| st.key_id != key_id(&key.verifying_key()));
    let reason = reason(args)?;
    Ok(Plan {
        repo,
        head,
        tree,
        base,
        dirty,
        out_dir,
        staging,
        trash,
        key,
        session,
        signed_in,
        reason,
        suffix,
        started_at,
        started_mono,
        deadline_mono: started_mono.saturating_add(MAX_RUN_SECS * 1000),
    })
}

/// The wall clock as RFC 3339. A clock past year 9999 is an error, not an abort.
fn timestamp(w: &World) -> Result<String, Stop> {
    let now = w.clock.now_unix_ms();
    rfc3339_utc(now).ok_or_else(|| {
        Stop::Internal(format!(
            "the system clock reads {now} ms after 1970, past year 9999"
        ))
    })
}

/// What to do when the commit has no vibecheck.toml: the first thing a
/// newcomer sees, so it says how to start.
pub fn not_set_up(commit: &str) -> String {
    format!(
        "{} has no {CONFIG_FILE}, so there is nothing to check yet. To start: run \
         `vibecheck adopt`, commit what it writes, then run `vibecheck`",
        commit.get(..12).unwrap_or(commit)
    )
}

fn resolve(w: &World, repo: &Path, rev: &str, flag: &str) -> Result<String, Stop> {
    w.git
        .resolve_commit(repo, rev)
        .map_err(internal)?
        .ok_or_else(|| Stop::Usage(format!("{flag} {rev:?} does not name a commit")))
}

fn out_dir(args: &VerifyArgs, cwd: &Path, repo: &Path, head: &str) -> Result<PathBuf, Stop> {
    Ok(match &args.out {
        Some(p) => absolute(cwd, p)?,
        None => repo.join(".vibecheck").join("out").join(head),
    })
}

/// Everything verify writes inside the repo must be gitignored, so the user's
/// checkout never shows a new file (invariant 6); the finished bundle is then
/// committed on purpose, outside the attested tree. That includes the staging and trash dirs
/// beside `--out`, so ignoring only `--out` itself is not enough.
fn ensure_ignored(w: &World, repo: &Path, path: &Path) -> Result<(), Stop> {
    if path.starts_with(repo) && !w.git.is_ignored(repo, path).map_err(internal)? {
        return Err(Stop::Usage(format!(
            "{} is not gitignored; vibecheck writes the bundle and temp dirs beside --out, so \
             ignore the directory that holds it, such as .vibecheck/ (vibecheck init does this)",
            path.display()
        )));
    }
    Ok(())
}

fn session(w: &World, args: &VerifyArgs) -> Result<Option<String>, Stop> {
    let session = args
        .session
        .clone()
        .or_else(|| w.proc.env_var("VIBECHECK_SESSION"));
    if let Some(s) = &session {
        if s.len() > MAX_SESSION_BYTES || s.chars().any(char::is_control) {
            return Err(Stop::Usage(format!(
                "session id must be at most {MAX_SESSION_BYTES} bytes, no control characters"
            )));
        }
    }
    Ok(session)
}

fn reason(args: &VerifyArgs) -> Result<Option<String>, Stop> {
    let Some(r) = &args.nothing_to_show else {
        return Ok(None);
    };
    let r = r.trim();
    if r.is_empty() || r.len() > MAX_REASON_BYTES || r.chars().any(char::is_control) {
        return Err(Stop::Usage(format!(
            "--nothing-to-show must be one line of 1 to {MAX_REASON_BYTES} bytes"
        )));
    }
    Ok(Some(r.to_string()))
}

/// Invariant 5: the worktree is removed, or its path is reported.
fn finish_worktree(w: &World, plan: &Plan, worktree: &Path, keep: bool) {
    if keep {
        w.proc.stderr_line(&format!(
            "vibecheck: kept worktree at {}",
            worktree.display()
        ));
        return;
    }
    if let Err(e) = w.git.worktree_remove(&plan.repo, worktree) {
        w.proc.stderr_line(&format!(
            "vibecheck: could not remove worktree at {}: {e}",
            worktree.display()
        ));
    }
}

fn run_in_worktree(
    w: &World,
    args: &VerifyArgs,
    plan: &Plan,
    worktree: &Path,
) -> Result<(Attestation, Option<RunsTarget>), Stop> {
    // The attested tree leaves out `.vibecheck/`, so nothing in it may reach
    // a check: a script kept there could change without changing the tree.
    let own = worktree.join(".vibecheck");
    if w.fs.exists(&own).map_err(internal)? {
        w.fs.remove_dir_all(&own).map_err(internal)?;
    }
    let config_path = worktree.join(CONFIG_FILE);
    if !w.fs.exists(&config_path).map_err(internal)? {
        return Err(Stop::Usage(not_set_up(&plan.head)));
    }
    let config_bytes =
        w.fs.read(&config_path, MAX_CONFIG_BYTES)
            .map_err(|e| Stop::Usage(format!("cannot read {CONFIG_FILE} at {}: {e}", plan.head)))?;
    let config = config::parse(&config_bytes).map_err(Stop::Usage)?;
    let (env, gitconfig) = step_env(w, plan, worktree, &config)?;
    let numstat = w
        .git
        .diff_numstat(&plan.repo, &plan.base, &plan.head)
        .map_err(internal)?;
    let change = parse_numstat(&numstat).map_err(internal)?;
    let config = skip_unchanged(w, config, &change)?;
    let skipped = config.skipped;
    let config = config.config;
    let pp = promise_plan(w, plan, &change)?;
    let staging = &plan.staging;
    let settings_before = global_settings::fingerprint(w);
    let result = take_caches(w, plan, worktree, &config).and_then(|()| {
        make_log_dirs(w, staging)?;
        run_head(w, plan, worktree, &config, &env, &pp)
    });
    return_caches(w, plan, worktree, &config);
    let result = result.and_then(|head| {
        let base = if pp.cmp.new.is_empty() && pp.reruns.is_empty() {
            BaseRun::default()
        } else {
            run_base(w, args, plan, &config, &env, &pp)?
        };
        let origins = run_origins(w, args, plan, &config, &env, &pp)?;
        let settings_changed =
            global_settings::changed(&settings_before, &global_settings::fingerprint(w));
        if let Some(line) = global_settings::not_proven_line(&settings_changed) {
            w.proc
                .stderr_line(&format!("vibecheck: warning: not proven {line}"));
        }
        let parts = Parts {
            settings_changed,
            config_bytes: &config_bytes,
            env: &env,
            skipped,
            change,
            head,
            base,
            origins,
            pp: &pp,
        };
        assemble_and_publish(w, args, plan, &config, parts)
    });
    let result = result.map(|bundle| (bundle, config.runs.clone()));
    if let Some(path) = &gitconfig {
        warn(w, "could not remove", path, w.fs.remove_file(path));
    }
    if result.is_err() {
        // A staging dir never holds a file named attestation.json, so validate
        // rejects it anyway; this is only tidying.
        let leftover = w.fs.exists(staging).unwrap_or(true);
        if leftover {
            warn(w, "could not remove", staging, w.fs.remove_dir_all(staging));
        }
    }
    result
}

fn warn(w: &World, what: &str, path: &Path, result: Result<(), String>) {
    if let Err(e) = result {
        w.proc.stderr_line(&format!(
            "vibecheck: warning: {what} {}: {e}",
            path.display()
        ));
    }
}

/// Set for every step, to the merge-base the run compares against.
pub const BASE_VAR: &str = "VIBECHECK_BASE_COMMIT";

fn make_log_dirs(w: &World, staging: &Path) -> Result<(), Stop> {
    for dir in LOG_DIRS {
        w.fs.create_dir_all(&staging.join(dir)).map_err(internal)?;
    }
    Ok(())
}

/// Every directory a bundle's logs go in, deepest first, for fsync.
const LOG_DIRS: [&str; 7] = [
    "logs/setup",
    "logs/base/setup",
    "logs/base",
    "logs/claims/before",
    "logs/claims/after",
    "logs/claims/old-test",
    "logs/claims",
];

/// The promises at the base and at the new code, read from git so nothing in
/// a worktree can change them, and the test files new claims need.
struct PromisePlan {
    file_sha256: Option<String>,
    base_file_sha256: Option<String>,
    cmp: Comparison,
    /// Test files of new claims as committed in the new code, to copy into
    /// the base copy.
    copies: Vec<FileCopy>,
    /// For each copy, the file as the base tracks it, if it does. A shared
    /// test helper the change edited is put back after the old-code runs, so
    /// the base copy reads as unchanged only if nothing else was touched.
    base_versions: Vec<Option<FileCopy>>,
    /// One per kept claim, in `Comparison` order: its old test's files when
    /// the change edited its test, empty otherwise.
    old_tests: Vec<OldTest>,
    /// Every tracked file at the new code, for `deps_sha256`.
    tree: Vec<TreeEntry>,
    /// Kept claims, by index in `cmp.kept`, whose test this change edited
    /// and whose code it touched: their new test also runs on the base.
    reruns: Vec<usize>,
    /// Kept claims whose test this change edited but whose code it did not
    /// touch, grouped by the old code their new test runs on instead.
    origins: Vec<OriginCopy>,
}

/// The code from before a claim's behavior existed: the base of its last
/// shown record at the run's base. The run's base has the same code as the
/// new one for these claims, so only this copy can show their new test.
struct OriginCopy {
    commit: String,
    /// Indices into `cmp.kept`.
    claims: Vec<usize>,
    copies: Vec<FileCopy>,
    base_versions: Vec<Option<FileCopy>>,
}

impl PromisePlan {
    /// Every claim whose test runs on the base: new ones, then reruns.
    fn on_base(&self) -> Vec<&Promise> {
        let reruns = self.reruns.iter().map(|&i| &self.cmp.kept[i].claim);
        self.cmp.new.iter().chain(reruns).collect()
    }
}

/// A file as git records it at one commit.
struct FileCopy {
    path: String,
    bytes: Vec<u8>,
    executable: bool,
}

/// The base's version of a kept claim's test files, to put in the new
/// code's worktree for one run, and what each path holds at the new code,
/// to put back afterwards (`None`: not tracked there, so removed).
#[derive(Default)]
struct OldTest {
    files: Vec<FileCopy>,
    restore: Vec<(String, Option<FileCopy>)>,
}

/// Reads `path` at `commit`, counting it towards `total`.
fn read_copy(
    w: &World,
    plan: &Plan,
    commit: &str,
    tree: &[TreeEntry],
    path: &str,
    total: &mut u64,
) -> Result<Option<FileCopy>, Stop> {
    let bytes = w
        .git
        .read_file_at(&plan.repo, commit, path, MAX_PROMISE_FILE_BYTES)
        .map_err(Stop::Usage)?;
    let Some(bytes) = bytes else {
        return Ok(None);
    };
    *total += bytes.len() as u64;
    if *total > MAX_PROMISE_COPY_BYTES {
        return Err(Stop::Usage(format!(
            "{PROMISES_FILE}: the claims' test files to copy add up to more than \
             {MAX_PROMISE_COPY_BYTES} bytes"
        )));
    }
    let executable = tree.iter().any(|e| e.path == path && e.mode == "100755");
    Ok(Some(FileCopy {
        path: path.to_string(),
        bytes,
        executable,
    }))
}

fn write_copy(w: &World, root: &Path, c: &FileCopy) -> Result<(), Stop> {
    let path = root.join(&c.path);
    if let Some(parent) = path.parent() {
        w.fs.create_dir_all(parent).map_err(internal)?;
    }
    if c.executable {
        w.fs.write_executable(&path, &c.bytes).map_err(internal)
    } else {
        w.fs.write_atomic(&path, &c.bytes, false).map_err(internal)
    }
}

impl PromisePlan {
    fn hashes(&self, c: &Promise) -> Result<(String, String), Stop> {
        Ok((c.sha256().map_err(internal)?, deps_sha256(c, &self.tree)))
    }
}

fn read_promises(
    w: &World,
    plan: &Plan,
    commit: &str,
    which: &str,
) -> Result<(Option<String>, Vec<Promise>), Stop> {
    let bytes = w
        .git
        .read_file_at(&plan.repo, commit, PROMISES_FILE, MAX_CLAIMS_BYTES)
        .map_err(Stop::Usage)?;
    let Some(bytes) = bytes else {
        return Ok((None, Vec::new()));
    };
    let parsed = claims::parse(&bytes).map_err(|e| Stop::Usage(format!("{e} (at {which})")))?;
    Ok((Some(sha256_hex(&bytes)), parsed))
}

/// The whole-tree default stays: narrowing it silently could leave out a
/// file a claim really depends on. Say why the note appears instead.
fn warn_whole_tree(w: &World, cmp: &claims::Comparison) {
    for k in cmp
        .kept
        .iter()
        .filter(|k| !k.touched.is_empty() && !k.claim.narrowed())
    {
        w.proc.stderr_line(&format!(
            "vibecheck: warning: claim {} lists no depends_on, so it depends on the whole \
             repo and every change reads as touching it; list the paths it depends on",
            k.claim.id
        ));
    }
}

/// Kept claims whose test this change edited and whose code it touched.
fn rerun_indices(cmp: &Comparison) -> Vec<usize> {
    (0..cmp.kept.len())
        .filter(|&i| {
            let k = &cmp.kept[i];
            k.old_test.is_some() && !k.touched.is_empty() && k.claim.fails_with().is_some()
        })
        .collect()
}

fn promise_plan(w: &World, plan: &Plan, change: &Change) -> Result<PromisePlan, Stop> {
    let (file_sha256, head) = read_promises(w, plan, &plan.head, "the new code")?;
    let (base_file_sha256, base) = read_promises(w, plan, &plan.base, "the base")?;
    let cmp = claims::compare(&base, &head, &change.paths);
    warn_whole_tree(w, &cmp);
    let listing = w.git.ls_tree(&plan.repo, &plan.head).map_err(internal)?;
    let tree = parse_ls_tree(&listing).map_err(internal)?;
    let reruns = rerun_indices(&cmp);
    let mut copies: Vec<FileCopy> = Vec::new();
    let mut total: u64 = 0;
    let rerun_claims = reruns.iter().map(|&i| &cmp.kept[i].claim);
    for p in cmp.new.iter().chain(rerun_claims) {
        for f in p.files() {
            if copies.iter().any(|c| &c.path == f) {
                continue;
            }
            let copy = read_copy(w, plan, &plan.head, &tree, f, &mut total)?.ok_or_else(|| {
                Stop::Usage(format!(
                    "{PROMISES_FILE}: promise {} lists {f}, which is not a file in {}",
                    p.id, plan.head
                ))
            })?;
            copies.push(copy);
        }
    }
    let base_tree = if copies.is_empty() && cmp.kept.iter().all(|k| k.old_test.is_none()) {
        Vec::new()
    } else {
        let listing = w.git.ls_tree(&plan.repo, &plan.base).map_err(internal)?;
        parse_ls_tree(&listing).map_err(internal)?
    };
    let mut base_versions = Vec::with_capacity(copies.len());
    for c in &copies {
        base_versions.push(read_copy(
            w, plan, &plan.base, &base_tree, &c.path, &mut total,
        )?);
    }
    let mut old_tests = Vec::with_capacity(cmp.kept.len());
    for k in &cmp.kept {
        let Some(old) = &k.old_test else {
            old_tests.push(OldTest::default());
            continue;
        };
        let mut t = OldTest::default();
        for f in old.files() {
            let copy =
                read_copy(w, plan, &plan.base, &base_tree, f, &mut total)?.ok_or_else(|| {
                    Stop::Usage(format!(
                        "{PROMISES_FILE}: claim {} lists {f}, which is not a file in the base {}",
                        old.id, plan.base
                    ))
                })?;
            t.files.push(copy);
            let now = read_copy(w, plan, &plan.head, &tree, f, &mut total)?;
            t.restore.push((f.clone(), now));
        }
        old_tests.push(t);
    }
    let origins = origin_copies(w, plan, &cmp, &tree, &mut total)?;
    Ok(PromisePlan {
        file_sha256,
        base_file_sha256,
        cmp,
        copies,
        base_versions,
        old_tests,
        tree,
        reruns,
        origins,
    })
}

/// Groups the edited-only kept tests by their origin, and reads the new
/// test files to copy there and what the origin tracks at those paths.
fn origin_copies(
    w: &World,
    plan: &Plan,
    cmp: &Comparison,
    tree: &[TreeEntry],
    total: &mut u64,
) -> Result<Vec<OriginCopy>, Stop> {
    let mut origins: Vec<OriginCopy> = Vec::new();
    for (i, k) in cmp.kept.iter().enumerate() {
        let edited_only =
            k.old_test.is_some() && k.touched.is_empty() && k.claim.fails_with().is_some();
        if !edited_only {
            continue;
        }
        let Some(commit) = shown_origin(w, plan, &k.claim)? else {
            continue;
        };
        match origins.iter_mut().find(|o| o.commit == commit) {
            Some(o) => o.claims.push(i),
            None => origins.push(OriginCopy {
                commit,
                claims: vec![i],
                copies: Vec::new(),
                base_versions: Vec::new(),
            }),
        }
    }
    for o in &mut origins {
        let listing = w.git.ls_tree(&plan.repo, &o.commit).map_err(internal)?;
        let origin_tree = parse_ls_tree(&listing).map_err(internal)?;
        for &i in &o.claims {
            for f in cmp.kept[i].claim.files() {
                if o.copies.iter().any(|c| &c.path == f) {
                    continue;
                }
                let copy = read_copy(w, plan, &plan.head, tree, f, total)?.ok_or_else(|| {
                    Stop::Usage(format!(
                        "{PROMISES_FILE}: claim {} lists {f}, which is not a file in {}",
                        cmp.kept[i].claim.id, plan.head
                    ))
                })?;
                o.base_versions
                    .push(read_copy(w, plan, &o.commit, &origin_tree, f, total)?);
                o.copies.push(copy);
            }
        }
    }
    Ok(origins)
}

/// The base of the claim's shown test evidence committed at the run's base,
/// if a record there passes the shared checker; the one named last in the
/// directory wins, so the choice does not depend on the machine. A claim
/// shown before evidence records existed has none: then the bundle that
/// showed it, if one qualifies (`shown_in_bundle`).
fn shown_origin(w: &World, plan: &Plan, claim: &Promise) -> Result<Option<String>, Stop> {
    let id = claim.id.as_str();
    let dir = format!("{EVIDENCE_DIR}/{id}");
    let names = w
        .git
        .ls_dir_at(&plan.repo, &plan.base, &dir, MAX_BUNDLES_READ)
        .unwrap_or_default();
    let mut found = None;
    for name in names {
        let at = |rel: &str, max| {
            w.git
                .read_file_at(&plan.repo, &plan.base, &format!("{dir}/{name}/{rel}"), max)
                .ok()
                .flatten()
        };
        let Some(bytes) = at(RECORD_FILE, MAX_RECORD_BYTES) else {
            continue;
        };
        let listed: Value = serde_json::from_slice(&bytes).unwrap_or_default();
        let mut logs = BTreeMap::new();
        for l in listed["logs"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_LOGS_PER_RECORD)
        {
            let rel = l["path"].as_str().unwrap_or_default();
            if let Some(log) = at(rel, MAX_LOG_READ_BYTES) {
                logs.insert(rel.to_string(), log);
            }
        }
        let raw = RawRecord {
            origin: format!("{dir}/{name} at {}", plan.base),
            bytes,
            logs,
            receipt: None,
        };
        let Ok(v) = evidence::check(&raw, &[]) else {
            continue;
        };
        let shown = v.kind == "test"
            && v.claim_id == id
            && v.outcome == Outcome::Holds
            && v.strength == Some(Strength::Shown);
        if let Some(b) = v.base_commit.filter(|_| shown) {
            if w.git
                .resolve_commit(&plan.repo, &b)
                .map_err(internal)?
                .as_deref()
                == Some(b.as_str())
            {
                found = Some(b);
            }
        }
    }
    match found {
        Some(b) => Ok(Some(b)),
        None => shown_in_bundle(w, plan, claim),
    }
}

/// The base of the newest bundle committed at the run's base that showed
/// this claim as new: it passes the shared bundle check and its logs match,
/// it passed, and it lists the claim as new with the same `claim_sha256`
/// and test command as now, failing on its old code and passing on its new.
/// Newest means its head is fewest commits behind the run's base; a head
/// that is not an ancestor of the base never counts, and a tie goes to the
/// directory named last, so every machine picks the same one.
fn shown_in_bundle(w: &World, plan: &Plan, claim: &Promise) -> Result<Option<String>, Stop> {
    let sha = claim.sha256().map_err(internal)?;
    let cx = evidence_flow::context(w, &plan.repo, crate::keys::Trust::default());
    let names = w
        .git
        .ls_dir_at(
            &plan.repo,
            &plan.base,
            evidence_flow::OUT_DIR,
            MAX_BUNDLES_READ,
        )
        .unwrap_or_default();
    let mut best: Option<(u64, String)> = None;
    for name in names {
        let dir = format!("{}/{name}", evidence_flow::OUT_DIR);
        let Ok(Some(bytes)) = w.git.read_file_at(
            &plan.repo,
            &plan.base,
            &format!("{dir}/{BUNDLE_FILE}"),
            MAX_BUNDLE_BYTES,
        ) else {
            continue;
        };
        let Ok(b) = crate::validate::check_bundle(&bytes, &cx.trust) else {
            continue;
        };
        let shown = b.result == Verdict::Pass
            && b.claims.as_ref().is_some_and(|p| {
                p.new.iter().any(|n| {
                    n.id == claim.id
                        && n.claim_sha256 == sha
                        && n.after.command == claim.run()
                        && crate::bundle::failed_before(p, n)
                        && crate::bundle::succeeded(&n.after)
                })
            });
        let loc = evidence_flow::Loc::Git {
            commit: plan.base.clone(),
            dir,
        };
        if !shown || evidence_flow::check_logs(w, &cx, &loc, &b).is_err() {
            continue;
        }
        let head = &b.subject.head_commit;
        let resolves = |c: &str| {
            w.git
                .resolve_commit(&plan.repo, c)
                .map(|r| r.as_deref() == Some(c))
        };
        if !resolves(head).map_err(internal)?
            || !resolves(&b.subject.base_commit).map_err(internal)?
        {
            continue;
        }
        if w.git
            .rev_list_count(&plan.repo, &plan.base, head)
            .map_err(internal)?
            != 0
        {
            continue;
        }
        let behind = w
            .git
            .rev_list_count(&plan.repo, head, &plan.base)
            .map_err(internal)?;
        if best.as_ref().is_none_or(|(n, _)| behind <= *n) {
            best = Some((behind, b.subject.base_commit.clone()));
        }
    }
    Ok(best.map(|(_, base)| base))
}

/// A promise's test as a step. Its id is the promise's, its log is derived.
fn promise_step(p: &Promise, log_path: String) -> Step {
    Step {
        id: p.id.clone(),
        kind: "promise".into(),
        run: p.run().to_string(),
        required: true,
        timeout_ms: p.timeout_ms(),
        log_path,
        locks: Vec::new(),
        when_changed: Vec::new(),
    }
}

/// The config with only the checks this change runs, and the ones it skips.
struct Selected {
    config: Config,
    skipped: Vec<SkippedCheck>,
}

/// Drops the checks none of whose files changed, then holds the steps left
/// to the run limit. A skipped check is recorded and named, never passed.
fn skip_unchanged(w: &World, config: Config, change: &Change) -> Result<Selected, Stop> {
    let (run, skip) = config::select(&config.checks, change);
    config::check_budget(&config.setup, &run).map_err(Stop::Usage)?;
    let skipped: Vec<SkippedCheck> = skip
        .into_iter()
        .map(|s| {
            w.proc.stderr_line(&format!(
                "vibecheck: skipping {}: no changed file matches its when_changed",
                s.id
            ));
            SkippedCheck {
                id: s.id,
                kind: s.kind,
                command: s.run,
                required: s.required,
                when_changed: s.when_changed,
            }
        })
        .collect();
    assert!(run.iter().any(|c| c.required));
    Ok(Selected {
        config: Config {
            checks: run,
            ..config
        },
        skipped,
    })
}

/// The first few lines of `git status --porcelain`, so a refusal names them.
fn changed_paths(status: &[u8]) -> String {
    const SHOWN: usize = 10;
    let text = String::from_utf8_lossy(status);
    let lines: Vec<&str> = text.split(['\n', '\0']).filter(|l| !l.is_empty()).collect();
    let mut out: Vec<String> = lines.iter().take(SHOWN).map(|l| format!("  {l}")).collect();
    if lines.len() > SHOWN {
        out.push(format!("  ... and {} more", lines.len() - SHOWN));
    }
    out.join("\n")
}

/// What ran in the new code's worktree.
struct HeadRun {
    setup: Vec<StepRecord>,
    checks: Vec<StepRecord>,
    /// New promises' tests, then kept ones', in `Comparison` order.
    afters: Vec<StepRecord>,
    /// One per kept claim: its old test on the new code, when it was edited.
    old_tests: Vec<Option<StepRecord>>,
    worktree_unchanged: bool,
    /// `Environment::tools`, asked after setup.
    tools: BTreeMap<String, String>,
}

fn run_head(
    w: &World,
    plan: &Plan,
    worktree: &Path,
    config: &Config,
    env: &[(String, String)],
    pp: &PromisePlan,
) -> Result<HeadRun, Stop> {
    let cmp = &pp.cmp;
    let setup = run_steps(w, plan, &config.setup, worktree, env)?;
    // Setup may install or run other versions; only the checks' count.
    drop(w.proc.take_seen());
    let checks = if config.parallel > 1 {
        run_together(w, plan, &config.checks, config.parallel, worktree, env)?
    } else {
        run_steps(w, plan, &config.checks, worktree, env)?
    };
    let tools = tool_versions(w, plan, worktree, env, &w.proc.take_seen());
    let steps: Vec<Step> = cmp
        .new
        .iter()
        .chain(cmp.kept.iter().map(|k| &k.claim))
        .map(|p| Step {
            locks: config.claim_test_locks(p.files()),
            ..promise_step(p, after_log_path(&p.id))
        })
        .collect();
    let afters = if config.claims_parallel > 1 {
        run_together(w, plan, &steps, config.claims_parallel, worktree, env)?
    } else {
        run_steps(w, plan, &steps, worktree, env)?
    };
    let mut worktree_unchanged = w.git.status(worktree, false).map_err(internal)?.is_empty();
    if !worktree_unchanged {
        w.proc
            .stderr_line("vibecheck: a step changed tracked files in the worktree; the run fails");
    }
    let old_tests = run_old_tests(w, plan, worktree, env, pp)?;
    if old_tests.iter().any(Option::is_some) {
        let restored = w.git.status(worktree, false).map_err(internal)?.is_empty();
        if worktree_unchanged && !restored {
            w.proc.stderr_line(
                "vibecheck: the worktree differs after putting the new tests back; the run fails",
            );
        }
        worktree_unchanged &= restored;
    }
    Ok(HeadRun {
        setup,
        checks,
        afters,
        old_tests,
        worktree_unchanged,
        tools,
    })
}

/// The version of each common toolchain the checks were seen running, from
/// the programs themselves: Erlang and Elixir from the files of the install
/// the running VM names, the others by asking the exact executable that ran.
/// A tool seen in more than one version, or whose version cannot be read, is
/// left out, as is every tool no check was seen running: nothing is guessed
/// from what vibecheck's own PATH would give.
fn tool_versions(
    w: &World,
    plan: &Plan,
    worktree: &Path,
    env: &[(String, String)],
    seen: &[SeenProcess],
) -> BTreeMap<String, String> {
    let mut found: BTreeMap<&'static str, BTreeSet<Option<String>>> = BTreeMap::new();
    let mut asked: BTreeMap<PathBuf, Option<String>> = BTreeMap::new();
    for p in seen {
        let base = p
            .exe
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if base == "beam.smp" || base == "beam" {
            found
                .entry("erlang")
                .or_default()
                .insert(erlang_version(w, &p.args));
            if let Some(ebin) = elixir_ebin(&p.args) {
                found
                    .entry("elixir")
                    .or_default()
                    .insert(elixir_version(w, &ebin));
            }
        } else if let Some((tool, flag)) = asked_tool(base) {
            if asked.len() >= MAX_TOOLS && !asked.contains_key(&p.exe) {
                found.entry(tool).or_default().insert(None);
                continue;
            }
            let n = asked.len();
            let version = asked
                .entry(p.exe.clone())
                .or_insert_with(|| ask_version(w, plan, worktree, env, &p.exe, flag, n))
                .clone();
            found.entry(tool).or_default().insert(version);
        }
    }
    let mut tools = BTreeMap::new();
    for (tool, versions) in found {
        match versions.iter().collect::<Vec<_>>().as_slice() {
            [Some(v)] if tools.len() < MAX_TOOLS => {
                tools.insert(tool.to_string(), v.clone());
            }
            [Some(_)] => {}
            _ => w.proc.stderr_line(&format!(
                "vibecheck: the checks ran {tool}, but not one version vibecheck could read; it is not recorded"
            )),
        }
    }
    tools
}

/// Executables asked for their version, and how.
fn asked_tool(base: &str) -> Option<(&'static str, &'static str)> {
    match base {
        "node" => Some(("node", "--version")),
        "go" => Some(("go", "version")),
        "rustc" => Some(("rustc", "--version")),
        b if b == "python3"
            || b == "python"
            || b.strip_prefix("python3.")
                .is_some_and(|v| v.bytes().all(|c| c.is_ascii_digit())) =>
        {
            Some(("python3", "--version"))
        }
        _ => None,
    }
}

fn arg_after<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

/// The Elixir code a BEAM runs, from `-elixir_root <lib>` or a `-pa` path
/// ending in elixir/ebin; absolute paths only.
fn elixir_ebin(args: &[String]) -> Option<PathBuf> {
    let from_root =
        arg_after(args, "-elixir_root").map(|r| Path::new(r).join("elixir").join("ebin"));
    let from_pa = args
        .windows(2)
        .find(|w| w[0] == "-pa" && w[1].trim_end_matches('/').ends_with("/elixir/ebin"))
        .map(|w| PathBuf::from(&w[1]));
    from_root.or(from_pa).filter(|p| p.is_absolute())
}

/// "Elixir <vsn>" from the elixir application file the VM loads.
fn elixir_version(w: &World, ebin: &Path) -> Option<String> {
    let app = w.fs.read(&ebin.join("elixir.app"), 64 * 1024).ok()?;
    let text = String::from_utf8_lossy(&app);
    let rest = text.split_once("{vsn,\"")?.1;
    let vsn = rest.split_once('"')?.0;
    tool_version_ok(vsn).then(|| format!("Elixir {vsn}"))
}

/// "Erlang/OTP <version>" from the install the VM names with `-root`.
fn erlang_version(w: &World, args: &[String]) -> Option<String> {
    let root = Path::new(arg_after(args, "-root")?);
    if !root.is_absolute() {
        return None;
    }
    let releases = root.join("releases");
    let data = w.fs.read(&releases.join("start_erl.data"), 4096).ok()?;
    let data = String::from_utf8_lossy(&data);
    let release = data.split_whitespace().nth(1)?;
    if !release.bytes().all(|c| c.is_ascii_digit()) || release.is_empty() {
        return None;
    }
    let full =
        w.fs.read(&releases.join(release).join("OTP_VERSION"), 4096)
            .ok()
            .map(|b| String::from_utf8_lossy(&b).trim().to_string())
            .filter(|v| v.starts_with(release) && tool_version_ok(v));
    Some(format!("Erlang/OTP {}", full.as_deref().unwrap_or(release)))
}

/// Asks one executable that ran for its version, by its own path, in the
/// worktree with the checks' environment; its first output line, or none.
fn ask_version(
    w: &World,
    plan: &Plan,
    worktree: &Path,
    env: &[(String, String)],
    exe: &Path,
    flag: &str,
    n: usize,
) -> Option<String> {
    let exe = exe.to_str()?;
    let log = PathBuf::from(format!("{}.tool-{n}", plan.staging.display()));
    let request = RunRequest {
        command: format!("'{}' {flag} 2>&1", exe.replace('\'', r"'\''")),
        cwd: worktree.to_path_buf(),
        env: env.to_vec(),
        inherit_env: false,
        log_path: log.clone(),
        timeout_ms: 20_000,
        log_limit_bytes: 64 * 1024,
    };
    let ran = w.proc.run(&request);
    let text = w.fs.read(&log, 64 * 1024).unwrap_or_default();
    if w.fs.remove_file(&log).is_err() {
        w.proc
            .stderr_line("vibecheck: could not remove a toolchain version file beside the bundle");
    }
    if !matches!(
        ran,
        Ok(RunOutcome {
            exit_code: Some(0),
            timed_out: false,
            log_limit_exceeded: false,
            ..
        })
    ) {
        return None;
    }
    let text = String::from_utf8_lossy(&text);
    let line = text.lines().map(str::trim).find(|l| !l.is_empty())?;
    tool_version_ok(line).then(|| line.to_string())
}

fn tool_version_ok(v: &str) -> bool {
    !v.is_empty() && v.len() <= MAX_TOOL_VERSION_BYTES && !v.chars().any(char::is_control)
}

/// For each kept claim whose test this change edited, the base's version
/// of its test files run on the new code, then the new files put back. A
/// weakened test then cannot hide that the new code breaks the claim.
fn run_old_tests(
    w: &World,
    plan: &Plan,
    worktree: &Path,
    env: &[(String, String)],
    pp: &PromisePlan,
) -> Result<Vec<Option<StepRecord>>, Stop> {
    let mut out = Vec::with_capacity(pp.cmp.kept.len());
    for (k, t) in pp.cmp.kept.iter().zip(&pp.old_tests) {
        let Some(old) = &k.old_test else {
            out.push(None);
            continue;
        };
        w.proc.stderr_line(&format!(
            "vibecheck: claim {}'s test was edited; running its old test on the new code too",
            old.id
        ));
        for c in &t.files {
            write_copy(w, worktree, c)?;
        }
        let step = promise_step(old, old_test_log_path(&old.id));
        let ran = run_steps(w, plan, std::slice::from_ref(&step), worktree, env);
        for (path, now) in &t.restore {
            match now {
                Some(c) => write_copy(w, worktree, c)?,
                None => w.fs.remove_file(&worktree.join(path)).map_err(internal)?,
            }
        }
        out.push(ran?.into_iter().next());
    }
    Ok(out)
}

/// What ran in the base copy.
struct BaseRun {
    setup: Vec<StepRecord>,
    /// One per claim run on the base, in `PromisePlan::on_base` order.
    befores: Vec<StepRecord>,
    matched: Vec<Option<String>>,
    unchanged: bool,
}

impl Default for BaseRun {
    fn default() -> Self {
        BaseRun {
            setup: Vec::new(),
            befores: Vec::new(),
            matched: Vec::new(),
            unchanged: true,
        }
    }
}

/// A kept claim's index, its edited test's run on its origin, the line
/// that matched its failure text there, and the origin as set up.
type OriginRun = (usize, StepRecord, Option<String>, Origin);

/// One copy of old code to run claims' tests on, with their test files
/// copied in from the new code.
struct OldCopy<'a> {
    commit: &'a str,
    /// Ends the worktree's name and says in messages what it is.
    label: String,
    copies: &'a [FileCopy],
    base_versions: &'a [Option<FileCopy>],
    setup: Vec<Step>,
    tests: Vec<Step>,
    markers: Vec<&'a str>,
}

/// A second clean copy, of the base, with only the new claims' test files
/// copied in from the new code. Each new claim's test must fail there.
fn run_base(
    w: &World,
    args: &VerifyArgs,
    plan: &Plan,
    config: &Config,
    env: &[(String, String)],
    pp: &PromisePlan,
) -> Result<BaseRun, Stop> {
    let on_base = pp.on_base();
    let copy = OldCopy {
        commit: &plan.base,
        label: "base".into(),
        copies: &pp.copies,
        base_versions: &pp.base_versions,
        setup: config
            .setup
            .iter()
            .enumerate()
            .map(|(i, s)| Step {
                id: base_setup_id(i),
                log_path: base_setup_log_path(i),
                ..s.clone()
            })
            .collect(),
        tests: on_base
            .iter()
            .map(|p| promise_step(p, before_log_path(&p.id)))
            .collect(),
        markers: on_base
            .iter()
            .map(|p| p.fails_with().unwrap_or_default())
            .collect(),
    };
    run_old(w, args, plan, config, env, &copy)
}

/// Each edited-only kept test on its origin: per kept index, its run there
/// and the origin's setup.
fn run_origins(
    w: &World,
    args: &VerifyArgs,
    plan: &Plan,
    config: &Config,
    env: &[(String, String)],
    pp: &PromisePlan,
) -> Result<Vec<OriginRun>, Stop> {
    let mut out = Vec::new();
    for (n, o) in pp.origins.iter().enumerate() {
        let claims: Vec<&Promise> = o.claims.iter().map(|&i| &pp.cmp.kept[i].claim).collect();
        let copy = OldCopy {
            commit: &o.commit,
            label: format!("origin-{}", n + 1),
            copies: &o.copies,
            base_versions: &o.base_versions,
            setup: config
                .setup
                .iter()
                .enumerate()
                .map(|(i, s)| Step {
                    id: origin_setup_id(i),
                    log_path: origin_setup_log_path(&o.commit, i),
                    ..s.clone()
                })
                .collect(),
            tests: claims
                .iter()
                .map(|p| promise_step(p, origin_before_log_path(&p.id)))
                .collect(),
            markers: claims
                .iter()
                .map(|p| p.fails_with().unwrap_or_default())
                .collect(),
        };
        for d in [
            format!("logs/origin/{}/setup", o.commit),
            "logs/claims/origin".into(),
        ] {
            w.fs.create_dir_all(&plan.staging.join(d))
                .map_err(internal)?;
        }
        let run = run_old(w, args, plan, config, env, &copy)?;
        let origin = Origin {
            commit: o.commit.clone(),
            setup: run.setup,
            unchanged: run.unchanged,
        };
        for ((&i, before), matched) in o.claims.iter().zip(run.befores).zip(run.matched) {
            out.push((i, before, matched, origin.clone()));
        }
    }
    Ok(out)
}

fn run_old(
    w: &World,
    args: &VerifyArgs,
    plan: &Plan,
    config: &Config,
    env: &[(String, String)],
    copy: &OldCopy,
) -> Result<BaseRun, Stop> {
    let worktree = cache_dir(w)?.join("worktrees").join(format!(
        "vibecheck-{}-{}-{}",
        &plan.head[..12],
        plan.suffix,
        copy.label
    ));
    w.proc.stderr_line(&format!(
        "vibecheck: checking claims against the {} {} in {}",
        copy.label,
        crate::flow::evidence::short(copy.commit),
        worktree.display()
    ));
    if let Err(e) = w
        .git
        .worktree_add_detached(&plan.repo, &worktree, copy.commit)
    {
        let removed = w.git.worktree_remove(&plan.repo, &worktree).is_ok()
            || !w.fs.exists(&worktree).unwrap_or(true);
        let left = if removed {
            String::new()
        } else {
            format!("; it may be left at {}", worktree.display())
        };
        return Err(Stop::Internal(format!(
            "cannot create the {} worktree: {e}{left}",
            copy.label
        )));
    }
    let result = prepare_old(w, &worktree, copy).and_then(|()| {
        let taken = take_caches(w, plan, &worktree, config);
        let run = taken.and_then(|()| run_befores(w, plan, &worktree, env, copy));
        return_caches(w, plan, &worktree, config);
        run
    });
    finish_worktree(w, plan, &worktree, args.keep_worktree);
    result
}

fn prepare_old(w: &World, worktree: &Path, copy: &OldCopy) -> Result<(), Stop> {
    let own = worktree.join(".vibecheck");
    if w.fs.exists(&own).map_err(internal)? {
        w.fs.remove_dir_all(&own).map_err(internal)?;
    }
    for c in copy.copies {
        write_copy(w, worktree, c)?;
    }
    Ok(())
}

fn run_befores(
    w: &World,
    plan: &Plan,
    worktree: &Path,
    env: &[(String, String)],
    copy: &OldCopy,
) -> Result<BaseRun, Stop> {
    let setup = run_steps(w, plan, &copy.setup, worktree, env)?;
    let befores = run_steps(w, plan, &copy.tests, worktree, env)?;
    // Put back what the old code tracks where a copy replaced it, but only
    // if the copy is as written: a step that edited it changed the old code.
    // New test files stay, untracked, so only edits to the old code count.
    let mut copies_intact = true;
    for (c, old) in copy.copies.iter().zip(copy.base_versions) {
        let Some(old) = old else { continue };
        let now = w.fs.read(&worktree.join(&c.path), MAX_PROMISE_FILE_BYTES);
        copies_intact &= now.is_ok_and(|b| b == c.bytes);
        write_copy(w, worktree, old)?;
    }
    let unchanged = copies_intact && w.git.status(worktree, false).map_err(internal)?.is_empty();
    if !unchanged {
        w.proc.stderr_line(&format!(
            "vibecheck: a step changed tracked files in the {} copy; no claim counts as shown there",
            copy.label
        ));
    }
    let mut matched = Vec::with_capacity(befores.len());
    for (rec, marker) in befores.iter().zip(&copy.markers) {
        let log =
            w.fs.read(&plan.staging.join(&rec.log_path), MAX_LOG_READ_BYTES)
                .map_err(internal)?;
        matched.push(matched_line(&log, marker));
    }
    Ok(BaseRun {
        setup,
        befores,
        matched,
        unchanged,
    })
}

/// The first log line holding `marker`, cut to `MAX_MATCHED_LINE_BYTES`
/// around it. Only valid UTF-8 counts, so the line is an exact substring of
/// the log that anyone can find again.
pub fn matched_line(log: &[u8], marker: &str) -> Option<String> {
    if marker.is_empty() {
        return None;
    }
    let m = marker.as_bytes();
    for line in log.split(|b| *b == b'\n') {
        let Some(pos) = line.windows(m.len()).position(|win| win == m) else {
            continue;
        };
        let lead = MAX_MATCHED_LINE_BYTES.saturating_sub(m.len()) / 2;
        let mut start = pos.saturating_sub(lead);
        let mut end = (start + MAX_MATCHED_LINE_BYTES).min(line.len());
        // Widen to whole UTF-8 characters.
        while start > 0 && (line[start] & 0xC0) == 0x80 {
            start -= 1;
        }
        while end < line.len() && (line[end] & 0xC0) == 0x80 {
            end += 1;
        }
        let Ok(text) = std::str::from_utf8(&line[start..end]) else {
            continue;
        };
        let text = text.strip_suffix('\r').unwrap_or(text);
        if text.contains(marker) {
            return Some(text.to_string());
        }
    }
    None
}

struct Parts<'a> {
    /// Global settings files the run changed (`global_settings`).
    settings_changed: Vec<String>,
    config_bytes: &'a [u8],
    env: &'a [(String, String)],
    skipped: Vec<SkippedCheck>,
    change: Change,
    head: HeadRun,
    base: BaseRun,
    /// Per kept index, its edited test's run on its origin.
    origins: Vec<OriginRun>,
    pp: &'a PromisePlan,
}

/// The kept claims' records; `befores` and `matched` hold what is left of
/// the base run after the new claims, one per rerun.
fn kept_records(
    pp: &PromisePlan,
    kept_afters: &[StepRecord],
    old_tests: &[Option<StepRecord>],
    (mut befores, mut matched): (
        impl Iterator<Item = StepRecord>,
        impl Iterator<Item = Option<String>>,
    ),
    origins: Vec<OriginRun>,
) -> Result<Vec<KeptRecord>, Stop> {
    let cmp = &pp.cmp;
    let mut reruns = Vec::with_capacity(pp.reruns.len());
    for &i in &pp.reruns {
        let (Some(before), Some(matched_line)) = (befores.next(), matched.next()) else {
            break;
        };
        reruns.push((i, before, matched_line, None));
    }
    for (i, before, matched_line, origin) in origins {
        reruns.push((i, before, matched_line, Some(origin)));
    }
    let mut kept = Vec::with_capacity(cmp.kept.len());
    for (i, ((k, after), old_test)) in cmp.kept.iter().zip(kept_afters).zip(old_tests).enumerate() {
        let rerun =
            reruns
                .iter()
                .find(|(j, _, _, _)| *j == i)
                .map(|(_, before, matched_line, origin)| Rerun {
                    fails_with: k.claim.fails_with().unwrap_or_default().to_string(),
                    before: before.clone(),
                    matched_line: matched_line.clone(),
                    origin: origin.clone(),
                });
        let (claim_sha256, deps_sha256) = pp.hashes(&k.claim)?;
        kept.push(KeptRecord {
            id: k.claim.id.clone(),
            claim_sha256,
            deps_sha256,
            says: k.claim.says.clone(),
            added: k.added,
            changes: k.changes.clone(),
            after: after.clone(),
            old_test: old_test.clone(),
            touched_count: k.touched.len() as u64,
            touched: k.touched.iter().take(MAX_TOUCHED_LISTED).cloned().collect(),
            rerun,
        });
    }
    Ok(kept)
}

fn promise_record(
    plan: &Plan,
    pp: &PromisePlan,
    head: &HeadRun,
    base: BaseRun,
    origins: Vec<OriginRun>,
) -> Result<ClaimsRecord, Stop> {
    let cmp = &pp.cmp;
    let (new_afters, kept_afters) = head.afters.split_at(cmp.new.len());
    let mut befores = base.befores.into_iter();
    let mut matched = base.matched.into_iter();
    let mut new = Vec::with_capacity(cmp.new.len());
    for (p, after) in cmp.new.iter().zip(new_afters) {
        let (claim_sha256, deps_sha256) = pp.hashes(p)?;
        new.push(NewRecord {
            id: p.id.clone(),
            claim_sha256,
            deps_sha256,
            says: p.says.clone(),
            files: p.files().to_vec(),
            fails_with: p.fails_with().unwrap_or_default().to_string(),
            before: befores.next().unwrap_or_else(|| after.clone()),
            matched_line: matched.next().flatten(),
            after: after.clone(),
        });
    }
    let kept = kept_records(
        pp,
        kept_afters,
        &head.old_tests,
        (befores, matched),
        origins,
    )?;
    let removed = cmp
        .removed
        .iter()
        .map(|r| RemovedRecord {
            id: r.id.clone(),
            says: r.says.clone(),
        })
        .collect();
    Ok(ClaimsRecord {
        set_up: pp.file_sha256.is_some() || pp.base_file_sha256.is_some(),
        file_sha256: pp.file_sha256.clone(),
        base_file_sha256: pp.base_file_sha256.clone(),
        reason: plan.reason.clone(),
        base_unchanged: base.unchanged,
        base_setup: base.setup,
        new,
        kept,
        removed,
        untested: cmp
            .untested_changes
            .iter()
            .map(|(c, changes)| {
                Ok(UntestedRecord {
                    id: c.id.clone(),
                    says: c.says.clone(),
                    claim_sha256: c.sha256().map_err(internal)?,
                    changes: changes.clone(),
                })
            })
            .collect::<Result<_, Stop>>()?,
        evidence: None,
    })
}

/// What the bundle says about where the run happened.
fn environment(
    args: &VerifyArgs,
    plan: &Plan,
    config: &Config,
    env: &[(String, String)],
    config_bytes: &[u8],
    head: &HeadRun,
) -> Environment {
    Environment {
        clean_worktree: head.worktree_unchanged,
        dirty: plan.dirty,
        platform: args.platform.clone(),
        vibecheck_version: args.version.clone(),
        env_passed: env.iter().map(|(k, _)| k.clone()).collect(),
        caches_shared: config.cache_dirs.clone(),
        config_sha256: sha256_hex(config_bytes),
        tools: head.tools.clone(),
        tools_from_own_path: BTreeMap::new(),
        global_settings_changed: Vec::new(),
    }
}

fn assemble_and_publish(
    w: &World,
    args: &VerifyArgs,
    plan: &Plan,
    config: &Config,
    parts: Parts,
) -> Result<Attestation, Stop> {
    let Parts {
        settings_changed,
        config_bytes,
        env,
        skipped,
        change,
        head,
        base,
        origins,
        pp,
    } = parts;
    let on_base = pp.cmp.new.len() + pp.reruns.len();
    assert!(base.befores.len() == on_base || base.befores.is_empty());
    assert!(base.befores.len() == on_base || on_base == 0);
    let mut record = promise_record(plan, pp, &head, base, origins)?;
    let repo_url = w
        .git
        .remote_url(&plan.repo)
        .map_err(internal)?
        .map(|u| strip_credentials(&u));
    let mut environment = environment(args, plan, config, env, config_bytes, &head);
    environment.global_settings_changed = settings_changed;
    let (result, evidence) = compute_verdict(
        &head.setup,
        &head.checks,
        head.worktree_unchanged,
        Some(&record),
    );
    record.evidence = evidence;
    let finished_at = timestamp(w)?;
    let mut bundle = Attestation {
        schema: SCHEMA.into(),
        subject: Subject {
            repo: repo_url.unwrap_or_default(),
            head_commit: plan.head.clone(),
            tree_hash: plan.tree.clone(),
            base_commit: plan.base.clone(),
        },
        change,
        environment,
        agent: Agent {
            session: plan.session.clone(),
        },
        setup: head.setup,
        checks: head.checks,
        skipped,
        claims: Some(record),
        result,
        started_at: plan.started_at.clone(),
        finished_at,
        signature: Signature {
            alg: SIGNATURE_ALG.into(),
            key_id: key_id(&plan.key.verifying_key()),
            public_key: encode_public_key(&plan.key.verifying_key())
                .trim_end()
                .to_string(),
            sig: String::new(),
        },
    };
    let session = sign_bundle(&mut bundle, &plan.key, plan.signed_in.as_ref())?;
    checkpoint(w)?;
    publish(w, plan, &bundle, session.as_ref())?;
    log_run(w, plan, &bundle);
    Ok(bundle)
}

/// The bundle is published, so the exit code must now follow its result
/// (invariant 4); a missing run-log line is reported, not fatal.
fn log_run(w: &World, plan: &Plan, bundle: &Attestation) {
    let duration_ms = w.clock.monotonic_ms().saturating_sub(plan.started_mono);
    let out = plan.out_dir.join(BUNDLE_FILE);
    if let Err(e) = runs::append(w, &plan.repo, bundle, duration_ms, &out) {
        w.proc.stderr_line(&format!(
            "vibecheck: warning: this run is missing from .vibecheck/runs.jsonl: {}",
            e.message()
        ));
    }
}

/// Commits the bundle and its logs on the current branch, so the proof
/// travels with the code. The attested tree leaves out `.vibecheck/`, so the
/// commit does not change it. Like the run log, a failure is a warning and
/// never changes the bundle or the exit code.
fn commit_proof(w: &World, plan: &Plan, bundle: &Attestation, dirs: &[PathBuf]) {
    // Committed logs leave with every push, so they get the same scan as the
    // hidden-ref upload; only variable names are printed, never values.
    let refusal = match results::leaked_variables(w, bundle, &plan.out_dir) {
        Ok(leaked) if leaked.is_empty() => None,
        Ok(leaked) => Some(format!(
            "the logs contain the value of {}, which the checks were not given",
            leaked.join(", ")
        )),
        Err(e) => Some(format!("cannot scan the logs: {}", e.message())),
    };
    if let Some(reason) = refusal {
        w.proc.stderr_line(&format!(
            "vibecheck: warning: proof not committed; it is only in {}: {reason}",
            plan.out_dir.display()
        ));
        return;
    }
    let message = format!(
        "vibecheck: {} for {}",
        bundle.result.as_str(),
        &plan.head[..12]
    );
    match w.git.commit_proof(&plan.repo, dirs, &message) {
        Ok(commit) => w.proc.stderr_line(&format!(
            "vibecheck: record committed as {}",
            commit.get(..12).unwrap_or(&commit)
        )),
        Err(e) => w.proc.stderr_line(&format!(
            "vibecheck: warning: record not committed; it is only in {}: {e}",
            plan.out_dir.display()
        )),
    }
}

/// Like the run log, a failure to push is a warning and never changes the
/// bundle or the exit code; the bundle stays on this machine either way.
fn publish_results(w: &World, plan: &Plan, target: &RunsTarget, bundle: &Attestation) {
    match results::publish(w, &plan.repo, target, bundle, &plan.out_dir, &plan.suffix) {
        Ok(place) => w
            .proc
            .stderr_line(&format!("vibecheck: full results pushed to {place}")),
        Err(e) => w.proc.stderr_line(&format!(
            "vibecheck: warning: full results kept only on this machine: {}",
            e.message()
        )),
    }
}

/// Only the variables the config allows reach the checks.
fn child_env(w: &World, config: &Config) -> Result<Vec<(String, String)>, Stop> {
    let mut env = Vec::with_capacity(config.env_pass.len());
    for name in &config.env_pass {
        if let Some(value) = w.proc.env_var(name) {
            if value.len() > MAX_ENV_VALUE_BYTES {
                return Err(Stop::Usage(format!(
                    "${name} is longer than {MAX_ENV_VALUE_BYTES} bytes"
                )));
            }
            env.push((name.clone(), value));
        }
    }
    env.extend(config.env_set.iter().cloned());
    Ok(env)
}

/// Name and value of each variable a step gets.
type StepEnv = Vec<(String, String)>;

/// Every step's environment: what the config passes and sets, the base
/// commit, and the run's own global git config (`run_gitconfig`), whose
/// path is returned so the run can remove it.
fn step_env(
    w: &World,
    plan: &Plan,
    worktree: &Path,
    config: &Config,
) -> Result<(StepEnv, Option<PathBuf>), Stop> {
    let mut env = child_env(w, config)?;
    // Checks may compare against the base, such as a check that kept
    // regression seeds were not deleted. Recorded in env_passed like the rest.
    env.retain(|(k, _)| k != BASE_VAR);
    env.push((BASE_VAR.to_string(), plan.base.clone()));
    let gitconfig = run_gitconfig(w, worktree, &env)?;
    if let Some(path) = &gitconfig {
        env.push((
            GIT_CONFIG_VAR.to_string(),
            path.to_string_lossy().into_owned(),
        ));
    }
    Ok((env, gitconfig))
}

pub const GIT_CONFIG_VAR: &str = "GIT_CONFIG_GLOBAL";

/// The run's own global git config, beside its worktree (never in the
/// bundle dir, which is committed): the machine's XDG git config, then
/// `~/.gitconfig`, in the order git reads them. Every step gets
/// GIT_CONFIG_GLOBAL pointing at it, so a check's `git config --global`
/// changes only this run's copy. None when the config passes or sets
/// GIT_CONFIG_GLOBAL itself.
fn run_gitconfig(
    w: &World,
    worktree: &Path,
    env: &[(String, String)],
) -> Result<Option<PathBuf>, Stop> {
    if env.iter().any(|(k, _)| k == GIT_CONFIG_VAR) {
        return Ok(None);
    }
    let mut sources = Vec::new();
    match w
        .proc
        .env_var("XDG_CONFIG_HOME")
        .filter(|x| Path::new(x).is_absolute())
    {
        Some(xdg) => sources.push(Path::new(&xdg).join("git/config")),
        None => {
            if let Some(home) = w
                .proc
                .env_var("HOME")
                .filter(|h| Path::new(h).is_absolute())
            {
                sources.push(Path::new(&home).join(".config/git/config"));
            }
        }
    }
    if let Some(home) = w
        .proc
        .env_var("HOME")
        .filter(|h| Path::new(h).is_absolute())
    {
        sources.push(Path::new(&home).join(".gitconfig"));
    }
    let mut bytes = Vec::new();
    for src in sources {
        if w.fs.exists(&src).map_err(internal)? {
            let part = w.fs.read(&src, MAX_GITCONFIG_BYTES).map_err(|e| {
                Stop::Usage(format!("cannot copy {} for the run: {e}", src.display()))
            })?;
            bytes.extend_from_slice(&part);
            bytes.push(b'\n');
        }
    }
    let mut path = worktree.as_os_str().to_owned();
    path.push(".gitconfig");
    let path = PathBuf::from(path);
    w.fs.write_atomic(&path, &bytes, true).map_err(internal)?;
    Ok(Some(path))
}

/// The most of the machine's git config a run copies.
const MAX_GITCONFIG_BYTES: u64 = 1024 * 1024;

/// Cache dirs live in a vibecheck-owned directory per repo, never in the
/// user's checkout (invariant 6). Each is moved into the worktree for the run
/// and back afterwards, rather than linked, so relative links that tools write
/// inside a cache (Mix's `_build`) stay valid. A cache another run holds
/// is missing here, so this run starts that one empty.
fn take_caches(w: &World, plan: &Plan, worktree: &Path, config: &Config) -> Result<(), Stop> {
    let root = cache_store(w, plan)?;
    for dir in &config.cache_dirs {
        let slot = worktree.join(dir);
        if w.fs.exists(&slot).map_err(internal)? {
            return Err(Stop::Usage(format!(
                "cache dir {dir} exists in the committed tree"
            )));
        }
        if let Some(parent) = slot.parent() {
            w.fs.create_dir_all(parent).map_err(internal)?;
        }
        let stored = root.join(dir);
        if w.fs.exists(&stored).map_err(internal)? {
            w.fs.rename(&stored, &slot).map_err(internal)?;
        } else {
            w.fs.create_dir_all(&slot).map_err(internal)?;
        }
    }
    Ok(())
}

/// Moves each cache back unless another run already returned one, in which
/// case this run's copy goes with the worktree. A cache that cannot be moved
/// back is lost, and the next run starts it empty.
fn return_caches(w: &World, plan: &Plan, worktree: &Path, config: &Config) {
    let Ok(root) = cache_store(w, plan) else {
        return;
    };
    for dir in config.cache_dirs.iter().rev() {
        let (slot, stored) = (worktree.join(dir), root.join(dir));
        let movable = w.fs.exists(&slot).unwrap_or(false) && !w.fs.exists(&stored).unwrap_or(true);
        if !movable {
            continue;
        }
        let parent_made = match stored.parent() {
            Some(parent) => w.fs.create_dir_all(parent),
            None => Ok(()),
        };
        warn(
            w,
            "could not keep cache",
            &slot,
            parent_made.and_then(|()| w.fs.rename(&slot, &stored)),
        );
    }
}

fn cache_store(w: &World, plan: &Plan) -> Result<PathBuf, Stop> {
    let repo_key = sha256_hex(plan.repo.to_string_lossy().as_bytes());
    Ok(cache_dir(w)?.join("caches").join(&repo_key[..16]))
}

/// Runs every step in order and keeps going after failures, so the bundle is complete.
fn run_steps(
    w: &World,
    plan: &Plan,
    steps: &[Step],
    worktree: &Path,
    env: &[(String, String)],
) -> Result<Vec<StepRecord>, Stop> {
    let mut records = Vec::with_capacity(steps.len());
    for step in steps {
        checkpoint(w)?;
        let request = request(w, plan, step, worktree, env);
        w.proc
            .stderr_line(&format!("vibecheck: running {}: {}", step.id, step.run));
        let start = w.clock.monotonic_ms();
        let outcome = w
            .proc
            .run(&request)
            .map_err(|e| Stop::Internal(format!("{}: could not run: {e}", step.id)))?;
        records.push(record(w, plan, step, outcome, start)?);
    }
    assert!(records.len() == steps.len());
    Ok(records)
}

/// Runs up to `parallel` steps (checks, or claim tests) at once, never two
/// that share a lock, and keeps going after failures. Records come back in
/// the given order whatever order the steps end in, so the bundle does not
/// depend on it. If the run stops early, every step still running is killed
/// first.
fn run_together(
    w: &World,
    plan: &Plan,
    steps: &[Step],
    parallel: usize,
    worktree: &Path,
    env: &[(String, String)],
) -> Result<Vec<StepRecord>, Stop> {
    let result = schedule(w, plan, steps, parallel, worktree, env);
    if result.is_err() {
        w.proc.stop_all();
    }
    result
}

fn schedule(
    w: &World,
    plan: &Plan,
    checks: &[Step],
    parallel: usize,
    worktree: &Path,
    env: &[(String, String)],
) -> Result<Vec<StepRecord>, Stop> {
    let mut records: Vec<Option<StepRecord>> = vec![None; checks.len()];
    let mut started = vec![false; checks.len()];
    // (job, index into checks, monotonic start)
    let mut running: Vec<(Job, usize, u64)> = Vec::with_capacity(parallel);
    // Each pass ends one check, so this bound is never the reason to stop.
    for _ in 0..=checks.len() {
        checkpoint(w)?;
        while running.len() < parallel {
            let Some(i) = next_startable(checks, &started, &running) else {
                break;
            };
            let step = &checks[i];
            let request = request(w, plan, step, worktree, env);
            w.proc
                .stderr_line(&format!("vibecheck: running {}: {}", step.id, step.run));
            let start = w.clock.monotonic_ms();
            let job = w
                .proc
                .start(&request)
                .map_err(|e| Stop::Internal(format!("{}: could not run: {e}", step.id)))?;
            started[i] = true;
            running.push((job, i, start));
        }
        if running.is_empty() {
            break;
        }
        let (job, outcome) = w.proc.wait_any().map_err(Stop::Internal)?;
        let at = running
            .iter()
            .position(|(j, _, _)| *j == job)
            .ok_or_else(|| Stop::Internal(format!("job {job} ended but was never started")))?;
        let (_, i, start) = running.swap_remove(at);
        let rec = record(w, plan, &checks[i], outcome, start)?;
        w.proc.stderr_line(&format!(
            "vibecheck: finished {}: {}",
            rec.id,
            if rec.exit_code == Some(0) && !rec.timed_out && !rec.log_limit_exceeded {
                "ok"
            } else {
                "FAILED"
            }
        ));
        records[i] = Some(rec);
    }
    let records: Vec<StepRecord> = records.into_iter().flatten().collect();
    if records.len() != checks.len() {
        return Err(Stop::Internal("not every step ran".into()));
    }
    Ok(records)
}

/// The first check in config order that has not started and shares no lock
/// with a running one.
fn next_startable(
    checks: &[Step],
    started: &[bool],
    running: &[(Job, usize, u64)],
) -> Option<usize> {
    (0..checks.len()).find(|&i| {
        !started[i]
            && running.iter().all(|&(_, r, _)| {
                checks[r]
                    .locks
                    .iter()
                    .all(|lock| !checks[i].locks.contains(lock))
            })
    })
}

fn request(
    w: &World,
    plan: &Plan,
    step: &Step,
    worktree: &Path,
    env: &[(String, String)],
) -> RunRequest {
    RunRequest {
        command: step.run.clone(),
        cwd: worktree.to_path_buf(),
        env: env.to_vec(),
        inherit_env: false,
        log_path: plan.staging.join(&step.log_path),
        timeout_ms: step_timeout(w, plan, step),
        log_limit_bytes: MAX_LOG_BYTES,
    }
}

fn record(
    w: &World,
    plan: &Plan,
    step: &Step,
    outcome: RunOutcome,
    start: u64,
) -> Result<StepRecord, Stop> {
    let duration_ms = w.clock.monotonic_ms().saturating_sub(start);
    let log_path = plan.staging.join(&step.log_path);
    w.fs.sync(&log_path).map_err(internal)?;
    let log = w.fs.read(&log_path, MAX_LOG_READ_BYTES).map_err(internal)?;
    Ok(StepRecord {
        id: step.id.clone(),
        kind: step.kind.clone(),
        command: step.run.clone(),
        required: step.required,
        exit_code: outcome.exit_code,
        signal: outcome.signal,
        timed_out: outcome.timed_out,
        log_limit_exceeded: outcome.log_limit_exceeded,
        duration_ms,
        log_path: step.log_path.clone(),
        log_sha256: sha256_hex(&log),
    })
}

/// The step's own timeout, cut to what is left of the run's time budget. A
/// step cut short this way is recorded as timed out, so it fails visibly.
fn step_timeout(w: &World, plan: &Plan, step: &Step) -> u64 {
    let left = plan.deadline_mono.saturating_sub(w.clock.monotonic_ms());
    if left < step.timeout_ms {
        w.proc.stderr_line(&format!(
            "vibecheck: {}: timeout cut to {left} ms, what is left of the {MAX_RUN_SECS} s run limit",
            step.id
        ));
    }
    step.timeout_ms.min(left)
}

/// Session first (over everything but both signatures), then the producer
/// key over everything but its own signature. Returns the session block,
/// which `publish` writes beside the bundle's fields.
fn sign_bundle(
    bundle: &mut Attestation,
    key: &SigningKey,
    signed_in: Option<&crate::session::SignedIn>,
) -> Result<Option<Value>, Stop> {
    let mut value = serde_json::to_value(&*bundle).map_err(|e| Stop::Internal(e.to_string()))?;
    crate::session::attach(&mut value, signed_in).map_err(internal)?;
    let message = signing_bytes(&value).map_err(internal)?;
    bundle.signature.sig = sign(key, &message);
    Ok(value.get("session").cloned())
}

/// The bundle appears whole or not at all, and only as
/// `<out>/attestation.json` (validate accepts no other file name). It is
/// written under a pending name, its directory is renamed into place, and the
/// final rename to `attestation.json` is the single commit point. A crash
/// before it leaves nothing validate accepts (invariant 3); after it, the
/// bundle is complete, so later failures are only warnings.
fn publish(
    w: &World,
    plan: &Plan,
    bundle: &Attestation,
    session: Option<&Value>,
) -> Result<(), Stop> {
    let bytes = file_bytes_with(bundle, session).map_err(internal)?;
    if bytes.len() as u64 > MAX_BUNDLE_BYTES {
        return Err(Stop::Internal(format!(
            "bundle is larger than {MAX_BUNDLE_BYTES} bytes"
        )));
    }
    let staging = &plan.staging;
    for dir in LOG_DIRS.iter().map(|d| staging.join(d)) {
        w.fs.sync(&dir).map_err(internal)?;
    }
    w.fs.sync(&staging.join("logs")).map_err(internal)?;
    w.fs.write_atomic(&staging.join(PENDING_FILE), &bytes, false)
        .map_err(internal)?;
    replace_out_dir(w, plan)?;
    let pending = plan.out_dir.join(PENDING_FILE);
    if let Err(e) = w.fs.rename(&pending, &plan.out_dir.join(BUNDLE_FILE)) {
        warn(
            w,
            "could not remove",
            &plan.out_dir,
            w.fs.remove_dir_all(&plan.out_dir),
        );
        return Err(internal(e));
    }
    warn(
        w,
        "could not fsync",
        &plan.out_dir,
        w.fs.sync(&plan.out_dir),
    );
    if let Some(parent) = plan.out_dir.parent() {
        warn(w, "could not fsync", parent, w.fs.sync(parent));
    }
    if w.fs.exists(&plan.trash).unwrap_or(true) {
        warn(
            w,
            "could not remove",
            &plan.trash,
            w.fs.remove_dir_all(&plan.trash),
        );
    }
    Ok(())
}

/// Moves a previous bundle for this head aside, first renaming its
/// attestation.json so validate stops accepting it, then moves staging in.
fn replace_out_dir(w: &World, plan: &Plan) -> Result<(), Stop> {
    if w.fs.exists(&plan.out_dir).map_err(internal)? {
        let old = plan.out_dir.join(BUNDLE_FILE);
        if w.fs.exists(&old).map_err(internal)? {
            w.fs.rename(&old, &plan.out_dir.join(REPLACED_FILE))
                .map_err(internal)?;
        }
        w.fs.rename(&plan.out_dir, &plan.trash).map_err(internal)?;
    }
    w.fs.rename(&plan.staging, &plan.out_dir).map_err(internal)
}

/// `https://user:token@host/x` becomes `https://host/x`; tokens never go in a bundle.
pub fn strip_credentials(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_string();
    };
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{}{}", &url[..scheme_end + 3], &rest[at + 1..]),
        None => url.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::strip_credentials;

    #[test]
    fn strips_userinfo_only() {
        assert_eq!(
            strip_credentials("https://u:t0k@github.com/a/b"),
            "https://github.com/a/b"
        );
        assert_eq!(
            strip_credentials("https://github.com/a/b@c"),
            "https://github.com/a/b@c"
        );
        assert_eq!(
            strip_credentials("git@github.com:a/b.git"),
            "git@github.com:a/b.git"
        );
    }
}
