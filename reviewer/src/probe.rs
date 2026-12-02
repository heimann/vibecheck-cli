//! The review run: in a clean worktree of the head commit, run each target
//! claim's test once as it is, then once per deliberate break in the code it
//! depends on, and record what each run shows.

use std::path::{Path, PathBuf};

use vibecheck_core::digest::sha256_hex;
use vibecheck_core::flow::{cache_dir, internal, Stop};
use vibecheck_core::traits::World;

use crate::claims::{covers, deps_sha256, may_break, Claim};
use crate::classify::{clean_run_usable, names_a_failure, verdict, Ended, RunVerdict};
use crate::limits::{MAX_SOURCE_BYTES, MUTANT_TIME_FACTOR, MUTANT_TIME_SLACK_MS};
use crate::mutate::{candidates, is_test_path, lang_of, sample, Candidates, Mutant};
use crate::plan::Plan;
use crate::record::MutantResult;
use crate::work::{apply, command, patch_text, restore, run_test, stamp, Ran, Scratch};

/// One claim the review attacked.
pub struct Target {
    pub claim: Claim,
    pub claim_sha256: String,
    pub deps_sha256: String,
    /// The test's run with no break in place; `None` for a claim without a test.
    pub clean: Option<Ran>,
    pub clean_usable: bool,
    /// Each break tried against this claim, with what its run showed.
    pub results: Vec<(Mutant, MutantResult)>,
    /// A break counted as caught only by the test's exit code: its log has
    /// no test runner's failure summary.
    pub exit_only: bool,
    /// For a kept claim whose test files this change edited: those files,
    /// and the run of the test as it was at the base, against this change.
    pub edited: Vec<String>,
    pub base_run: Option<Ran>,
}

impl Target {
    /// Where this claim's evidence record and its logs are written.
    pub fn dir(&self, root: &Path) -> PathBuf {
        root.join("evidence").join(&self.claim.id)
    }

    pub fn probed(&self) -> bool {
        self.clean_usable
    }
}

pub struct Probed {
    pub targets: Vec<Target>,
    pub candidates: Candidates,
    /// Breaks picked to try, and those of them that were not run (time, or
    /// the line no longer read as expected).
    pub sampled: Vec<Mutant>,
    pub not_tried: Vec<Mutant>,
    /// Changed code files with added lines that no probed claim depends on.
    pub uncovered: Vec<String>,
    /// Changed code files a probed claim depends on, but whose
    /// `[claim.review] mutate` leaves them out, so they were not broken.
    pub left_out: Vec<String>,
}

pub fn run(
    w: &World,
    s: &mut Scratch,
    plan: &Plan,
    worktree: &Path,
    max: usize,
) -> Result<Probed, Stop> {
    if !w.git.status(worktree, false).map_err(internal)?.is_empty() {
        return Err(Stop::Internal("the review worktree is not clean".into()));
    }
    // With no claim to break, nothing runs, so setup would only cost time.
    if plan.targets().is_empty() {
        return probe(w, s, plan, worktree, max);
    }
    let caches = take_caches(w, plan, worktree)?;
    let result = run_setup(w, s, plan, worktree).and_then(|()| probe(w, s, plan, worktree, max));
    return_caches(w, worktree, &caches);
    result
}

fn probe(
    w: &World,
    s: &mut Scratch,
    plan: &Plan,
    worktree: &Path,
    max: usize,
) -> Result<Probed, Stop> {
    let mut targets = Vec::new();
    for claim in plan.targets() {
        targets.push(baseline(w, s, plan, worktree, claim)?);
    }
    let covered = |path: &str| targets.iter().any(|t| t.probed() && covers(&t.claim, path));
    let breakable = |path: &str| {
        targets
            .iter()
            .any(|t| t.probed() && may_break(&t.claim, path))
    };
    let read_head = |path: &str| {
        w.fs.read(&worktree.join(path), MAX_SOURCE_BYTES)
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
    };
    let files: Vec<_> = plan
        .files
        .iter()
        .filter(|f| breakable(&f.path))
        .cloned()
        .collect();
    let found = candidates(&files, &read_head);
    // Changed code a claim depends on but its `[claim.review] mutate` leaves out.
    let left_out = plan
        .files
        .iter()
        .filter(|f| f.unreadable.is_none() && !f.added.is_empty())
        .filter(|f| lang_of(&f.path).is_some() && !is_test_path(&f.path))
        .filter(|f| covered(&f.path) && !breakable(&f.path))
        .map(|f| f.path.clone())
        .collect();
    let uncovered = plan
        .files
        .iter()
        .filter(|f| f.unreadable.is_none() && !f.added.is_empty())
        .filter(|f| lang_of(&f.path).is_some() && !is_test_path(&f.path) && !covered(&f.path))
        .map(|f| f.path.clone())
        .collect();
    let sampled = sample(&found.mutants, max);
    let mut not_tried = Vec::new();
    for (n, m) in sampled.iter().enumerate() {
        if w.proc.interrupted() {
            return Err(Stop::Interrupted);
        }
        if w.clock.monotonic_ms() >= plan.deadline_mono || !apply(w, worktree, m)? {
            not_tried.push(m.clone());
            continue;
        }
        if let Err(e) = stamp(w, s, worktree, &m.file) {
            restore(w, s, worktree, &m.file)?;
            return Err(e);
        }
        let tried = try_mutant(w, s, plan, worktree, &mut targets, m, n + 1);
        restore(w, s, worktree, &m.file)?;
        tried?;
    }
    Ok(Probed {
        targets,
        candidates: found,
        sampled,
        not_tried,
        uncovered,
        left_out,
    })
}

fn baseline(
    w: &World,
    s: &mut Scratch,
    plan: &Plan,
    worktree: &Path,
    claim: &Claim,
) -> Result<Target, Stop> {
    let mut target = Target {
        claim: claim.clone(),
        claim_sha256: claim.sha256().map_err(internal)?,
        deps_sha256: deps_sha256(claim, &plan.tree_entries),
        clean: None,
        clean_usable: false,
        results: Vec::new(),
        exit_only: false,
        edited: plan
            .edited_tests(claim)
            .iter()
            .map(|f| f.to_string())
            .collect(),
        base_run: None,
    };
    let Some(test) = &claim.test else {
        return Ok(target);
    };
    let dir = target.dir(&plan.staging);
    w.fs.create_dir_all(&dir.join("logs")).map_err(internal)?;
    w.fs.create_dir_all(&dir.join("patches"))
        .map_err(internal)?;
    w.proc.stderr_line(&format!(
        "vibecheck review: {}: running its test as committed",
        claim.id
    ));
    let timeout = remaining(w, plan).min(test.timeout_secs * 1000);
    let ran = run_test(
        w,
        worktree,
        &test.run,
        &plan.env,
        &dir.join("logs/clean.log"),
        timeout,
    )?;
    target.clean_usable = clean_run_usable(Ended {
        exit_code: ran.outcome.exit_code,
        timed_out: ran.outcome.timed_out,
        log: &ran.log,
    });
    target.clean = Some(ran);
    if !target.edited.is_empty() {
        target.base_run = Some(base_test(w, s, plan, worktree, &target, test)?);
    }
    Ok(target)
}

/// The progress line for one break.
fn break_line(id: &str, n: usize, line: u32, file: &str, op: &str) -> String {
    format!(
        "vibecheck review: {id}: break {n}, line {line} of {file}: {}",
        plain_operator(op)
    )
}

/// What a break did, in words, for the progress line.
fn plain_operator(op: &str) -> &str {
    match op {
        "equality" => "an equality test flipped",
        "comparison" => "a comparison flipped",
        "boundary" => "a boundary moved by one",
        "logic" => "and/or swapped",
        "arithmetic" => "arithmetic changed",
        "boolean" => "true and false swapped",
        "string" => "a string changed",
        "return-value" => "a return value changed",
        "negation" => "a negation dropped",
        "call" => "a call removed",
        "drop-branch" => "a branch removed",
        "force-branch" => "a branch always taken",
        "drop-chain-step" | "drop-pipe-step" => "a step removed",
        other => other,
    }
}

/// Runs the claim's test with its edited files as they were at the base,
/// against the change's code, then puts the change's files back. The base
/// had the same claim with the same test command and files.
fn base_test(
    w: &World,
    s: &mut Scratch,
    plan: &Plan,
    worktree: &Path,
    t: &Target,
    test: &crate::claims::ClaimTest,
) -> Result<Ran, Stop> {
    w.proc.stderr_line(&format!(
        "vibecheck review: {}: this change edited its test; running the test as it was at the base",
        t.claim.id
    ));
    let at = |commit: &str, path: &str| {
        w.git
            .read_file_at(&plan.repo, commit, path, MAX_SOURCE_BYTES)
            .map(|f| f.is_some())
            .map_err(internal)
    };
    let set = |s: &mut Scratch, commit: &str, path: &str, there: bool| {
        let q = crate::work::sh_quote(path);
        let cmd = if there {
            format!("git checkout --quiet {commit} -- {q}")
        } else {
            format!("git rm --quiet --force -- {q}")
        };
        command(w, s, worktree, &cmd).map(|_| ())
    };
    for path in &t.edited {
        set(s, &plan.base, path, at(&plan.base, path)?)?;
        stamp(w, s, worktree, path)?;
    }
    let ran = run_test(
        w,
        worktree,
        &test.run,
        &plan.env,
        &t.dir(&plan.staging).join("logs/base-test.log"),
        remaining(w, plan).min(test.timeout_secs * 1000),
    );
    for path in &t.edited {
        set(s, "HEAD", path, at(&plan.head, path)?)?;
        stamp(w, s, worktree, path)?;
    }
    if !w.git.status(worktree, false).map_err(internal)?.is_empty() {
        return Err(Stop::Internal(
            "a tracked file in the review worktree differs from the commit after the base's \
             test ran; the review stops rather than judge breaks on changed code"
                .into(),
        ));
    }
    ran
}

fn remaining(w: &World, plan: &Plan) -> u64 {
    plan.deadline_mono
        .saturating_sub(w.clock.monotonic_ms())
        .max(1)
}

/// Runs every probed claim that depends on the mutant's file with it in place.
fn try_mutant(
    w: &World,
    s: &mut Scratch,
    plan: &Plan,
    worktree: &Path,
    targets: &mut [Target],
    m: &Mutant,
    n: usize,
) -> Result<(), Stop> {
    let patch = patch_text(m);
    let patch_sha256 = sha256_hex(patch.as_bytes());
    let broken =
        w.fs.read(&worktree.join(&m.file), MAX_SOURCE_BYTES)
            .map_err(internal)?;
    for t in targets
        .iter_mut()
        .filter(|t| t.probed() && may_break(&t.claim, &m.file))
    {
        let (Some(test), Some(clean)) = (&t.claim.test, &t.clean) else {
            continue;
        };
        let dir = t.dir(&plan.staging);
        let name = format!("m{n:03}");
        w.fs.write_atomic(
            &dir.join(format!("patches/{name}.patch")),
            patch.as_bytes(),
            false,
        )
        .map_err(internal)?;
        let budget = clean.duration_ms.saturating_mul(MUTANT_TIME_FACTOR) + MUTANT_TIME_SLACK_MS;
        let timeout = budget.min(test.timeout_secs * 1000).min(remaining(w, plan));
        w.proc
            .stderr_line(&break_line(&t.claim.id, n, m.line, &m.file, m.operator));
        let log_path = format!("logs/{name}.log");
        let ran = run_test(
            w,
            worktree,
            &test.run,
            &plan.env,
            &dir.join(&log_path),
            timeout,
        )?;
        // A run that changed tracked code proves nothing about the break,
        // and the next claim's run must not see what it changed.
        let changed_tracked = !only_the_break(w, s, plan, worktree, m, &broken)?;
        let ended = vibecheck_core::evidence::MutantEnded {
            exit_code: ran.outcome.exit_code,
            timed_out: ran.outcome.timed_out,
            changed_tracked,
        };
        let run = Ended {
            exit_code: ended.exit_code,
            timed_out: ended.timed_out,
            log: &ran.log,
        };
        let base = Ended {
            exit_code: clean.outcome.exit_code,
            timed_out: clean.outcome.timed_out,
            log: &clean.log,
        };
        let result = verdict(run, changed_tracked, base);
        t.exit_only |= result == RunVerdict::Killed && !names_a_failure(&ran.log);
        t.results.push((
            m.clone(),
            MutantResult {
                path: m.file.clone(),
                line: Some(m.line),
                description: describe(m),
                patch_sha256: patch_sha256.clone(),
                result,
                killed_by: (result == RunVerdict::Killed).then(|| test.run.clone()),
                log_path,
                log_sha256: ran.log_sha256,
                ended: crate::record::STATES_RUNS.then_some(ended),
            },
        ));
    }
    Ok(())
}

/// True when the only tracked file that differs from the commit is the
/// broken one, still exactly as broken, apart from kept-failure files the
/// test only appended to (see `appended_kept_failures`), which it puts
/// back. Otherwise puts every tracked file back, puts the break in again,
/// and returns false.
fn only_the_break(
    w: &World,
    s: &mut Scratch,
    plan: &Plan,
    worktree: &Path,
    m: &Mutant,
    broken: &[u8],
) -> Result<bool, Stop> {
    let status = w.git.status(worktree, false).map_err(internal)?;
    let changed = changed_paths(&status);
    let now =
        w.fs.read(&worktree.join(&m.file), MAX_SOURCE_BYTES)
            .map_err(internal)?;
    let others: Vec<&str> = changed
        .iter()
        .copied()
        .filter(|p| *p != m.file.as_str())
        .collect();
    if changed.contains(&m.file.as_str())
        && now == broken
        && appended_kept_failures(w, plan, worktree, &others)?
    {
        for path in &others {
            command(
                w,
                s,
                worktree,
                &format!("git checkout --quiet -- {}", crate::work::sh_quote(path)),
            )?;
            stamp(w, s, worktree, path)?;
        }
        return Ok(true);
    }
    command(w, s, worktree, "git checkout --quiet -- .")?;
    if !apply(w, worktree, m)? {
        return Err(Stop::Internal(format!(
            "could not put the break at {}:{} back after a test changed tracked files",
            m.file, m.line
        )));
    }
    for path in changed.iter().copied().chain([m.file.as_str()]) {
        stamp(w, s, worktree, path)?;
    }
    Ok(false)
}

/// True when every path is a tracked `*.sim-regressions.jsonl`, the
/// append-only file where a property test keeps the cases it failed on,
/// and the run only added to its end. A test that records the failure it
/// just found has still caught the break; anything else it changed has not
/// been shown harmless.
fn appended_kept_failures(
    w: &World,
    plan: &Plan,
    worktree: &Path,
    paths: &[&str],
) -> Result<bool, Stop> {
    for path in paths {
        if !path.ends_with(".sim-regressions.jsonl") {
            return Ok(false);
        }
        let committed = w
            .git
            .read_file_at(worktree, &plan.head, path, MAX_SOURCE_BYTES)
            .map_err(internal)?;
        let Some(committed) = committed else {
            return Ok(false);
        };
        let Ok(now) = w.fs.read(&worktree.join(path), MAX_SOURCE_BYTES) else {
            return Ok(false);
        };
        if now.len() <= committed.len() || !now.starts_with(&committed) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Paths in `git status --porcelain=v1 -z` output.
fn changed_paths(status: &[u8]) -> Vec<&str> {
    let mut out = Vec::new();
    let mut entries = status.split(|b| *b == 0).filter(|e| e.len() > 3);
    while let Some(e) = entries.next() {
        out.push(std::str::from_utf8(&e[3..]).unwrap_or(""));
        if matches!(e[0], b'R' | b'C') {
            entries.next();
        }
    }
    out
}

/// Plain words for one break.
pub fn describe(m: &Mutant) -> String {
    let after = m.after.trim();
    let to = if after.is_empty() {
        "deleted it".to_string()
    } else {
        format!("changed it to `{after}`")
    };
    format!(
        "line {} of {}: took `{}` and {to} ({})",
        m.line,
        m.file,
        m.before.trim(),
        m.operator
    )
}

fn run_setup(w: &World, s: &mut Scratch, plan: &Plan, worktree: &Path) -> Result<(), Stop> {
    for (i, step) in plan.config.setup.iter().enumerate() {
        w.proc
            .stderr_line(&format!("vibecheck review: setup: {}", step.run));
        let log = s.dir.join(format!("setup-{i}.log"));
        let ran = run_test(
            w,
            worktree,
            &step.run,
            &plan.env,
            &log,
            step.timeout_ms.min(remaining(w, plan)),
        )?;
        if ran.outcome.exit_code != Some(0) || ran.outcome.timed_out {
            // The scratch dir holding the log is removed on the way out, so
            // the end of the log goes in the message.
            let lines: Vec<&str> = ran.log.lines().collect();
            let tail = lines[lines.len().saturating_sub(20)..].join("\n");
            return Err(Stop::Usage(format!(
                "setup step {:?} failed in the review worktree; the end of its log:\n{tail}",
                step.run
            )));
        }
    }
    if !w.git.status(worktree, false).map_err(internal)?.is_empty() {
        return Err(Stop::Usage(
            "a setup step changed tracked files; the review cannot judge breaks on changed code"
                .into(),
        ));
    }
    Ok(())
}

/// The reviewer keeps its own caches, never `verify`'s: a build cache that
/// has seen broken code must not reach the run that decides pass or fail.
fn take_caches(w: &World, plan: &Plan, worktree: &Path) -> Result<Vec<(PathBuf, PathBuf)>, Stop> {
    let key = sha256_hex(plan.repo.to_string_lossy().as_bytes());
    let root = cache_dir(w)?.join("review-caches").join(&key[..16]);
    let mut moved = Vec::new();
    for dir in &plan.config.cache_dirs {
        let (slot, stored) = (worktree.join(dir), root.join(dir));
        if w.fs.exists(&slot).map_err(internal)? {
            return Err(Stop::Usage(format!(
                "cache dir {dir} exists in the committed tree"
            )));
        }
        if let Some(parent) = slot.parent() {
            w.fs.create_dir_all(parent).map_err(internal)?;
        }
        if w.fs.exists(&stored).map_err(internal)? {
            w.fs.rename(&stored, &slot).map_err(internal)?;
        } else {
            w.fs.create_dir_all(&slot).map_err(internal)?;
        }
        moved.push((slot, stored));
    }
    Ok(moved)
}

fn return_caches(w: &World, worktree: &Path, moved: &[(PathBuf, PathBuf)]) {
    for (slot, stored) in moved.iter().rev() {
        let movable = slot.starts_with(worktree)
            && w.fs.exists(slot).unwrap_or(false)
            && !w.fs.exists(stored).unwrap_or(true);
        if !movable {
            continue;
        }
        let moved = match stored.parent() {
            Some(parent) => w.fs.create_dir_all(parent),
            None => Ok(()),
        }
        .and_then(|()| w.fs.rename(slot, stored));
        if let Err(e) = moved {
            w.proc
                .stderr_line(&format!("vibecheck review: warning: cache not kept: {e}"));
        }
    }
}
