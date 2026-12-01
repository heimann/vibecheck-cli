//! CI and vibecheck side by side on the same code, and when each CI job is
//! safe to switch off. Pure: every input was read and checked before.
//!
//! A job is compared at a commit only when CI tested exactly that commit's
//! code (a push or merge queue run, never a pull request's merge with its
//! base), vibecheck has a run of the same code that re-checks, and every CI
//! step that can decide the result has a vibecheck step that runs it.

use crate::github::{CiJob, CiRun};
use crate::translate::{Fate, JobPlan, Role, StepPlan};

/// One vibecheck step as its run recorded it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcStep {
    pub command: String,
    /// Its kind in vibecheck.toml, as the run's record keeps it.
    pub kind: String,
    pub ok: bool,
    /// One of vibecheck.toml's `[[setup]]` steps.
    pub setup: bool,
    /// `None` when it did not exit by itself.
    pub exit_code: Option<i32>,
    /// A line of its log saying a command was not found, when one does.
    pub missing: Option<String>,
    /// A line of its log naming vibecheck.toml, when one does.
    pub names_config: Option<String>,
    /// A line of its log saying a database table or column is missing.
    pub schema_drift: Option<String>,
}

/// A shell's exit codes for a command it could not start: not executable
/// (126) or not found (127), or a log saying a command was not found, as
/// when a task runner wraps the 127 in its own exit code. Such a step may
/// have checked nothing: its failure is the machine's, not the code's.
fn could_not_start(v: &VcStep) -> bool {
    matches!(v.exit_code, Some(126 | 127)) || v.missing.is_some()
}

/// The first line of a log that says a command was not found: bash's
/// `x: command not found`, dash's `sh: 1: x: not found`, or Go's
/// `executable file not found in $PATH`, or PostgreSQL lacking an
/// extension the code creates. Matching too much only ever
/// leaves a failure uncompared.
pub fn missing_command(log: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(log);
    text.lines()
        .map(|l| crate::ci_results::plain(l).trim().to_string())
        .find(|l| {
            l.ends_with(": command not found")
                || l.contains("executable file not found in $PATH")
                || (l.starts_with("sh: ") && l.ends_with(": not found"))
                // A database extension this machine's PostgreSQL lacks,
                // such as pgvector on a replay's own server.
                || (l.contains("extension \"") && l.contains("is not available"))
                || l.contains("could not open extension control file")
        })
        .map(|l| l.chars().take(200).collect())
}

/// A line of a failed log saying the database lacks a table or column the
/// code uses: on a replay, old code meets a database newer code shaped.
pub fn schema_drift(log: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(log);
    text.lines()
        .map(|l| crate::ci_results::plain(l).trim().to_string())
        .find(|l| {
            let l = l.to_lowercase();
            ((l.contains("relation \"") || l.contains("column \"")) && l.contains("does not exist"))
                || l.contains("undefined_table")
                || l.contains("undefined_column")
                || l.contains("no such table")
                || l.contains("no such column")
        })
        .map(|l| l.chars().take(200).collect())
}

/// The first line of a log that names vibecheck.toml. A replay adds that
/// file to CI's commit, so a failure naming it may be about the one file
/// CI's run never had. Matching too much only ever leaves a failure
/// uncompared.
pub fn names_config(log: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(log);
    text.lines()
        .map(|l| crate::ci_results::plain(l).trim().to_string())
        .find(|l| l.contains(vibecheck_core::config::CONFIG_FILE))
        .map(|l| l.chars().take(200).collect())
}

/// A vibecheck run of the code CI tested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VcRun {
    /// Where the bundle is, for the reader.
    pub source: String,
    /// Run by `vibecheck adopt --replay` on CI's code plus vibecheck.toml.
    pub replay: bool,
    pub steps: Vec<VcStep>,
    /// The toolchain versions the run recorded, by tool (`node`, `go`, ...):
    /// the first line each printed. A tool left out is unknown.
    pub tools: Vec<(String, String)>,
}

/// What CI and vibecheck said about one commit.
pub struct Sample<'a> {
    pub run: &'a CiRun,
    pub jobs: &'a [CiJob],
    /// The jobs as the workflow was written at that commit.
    pub plans: &'a [JobPlan],
    pub vc: &'a VcRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Pass,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    pub commit: String,
    pub workflow: String,
    /// The job's name as GitHub shows it, which is what branch protection requires.
    pub job: String,
    pub ci: Outcome,
    pub vc: Outcome,
    pub ci_url: String,
    pub vc_source: String,
    pub replay: bool,
    /// Both failed, and vibecheck failed the step CI failed at: a failure
    /// both caught, not two failures that happen to coincide.
    pub same_failure: bool,
    /// For a disagreement, what each side failed at.
    pub detail: String,
    /// vibecheck steps a replay left out, each with why its result there
    /// says nothing about the code.
    pub left_out: Vec<String>,
}

impl Comparison {
    /// Both passed, or both failed at the same step. Two failures at
    /// different steps never agree.
    pub fn agrees(&self) -> bool {
        self.ci == self.vc && (self.ci == Outcome::Pass || self.same_failure)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub commit: String,
    pub workflow: String,
    pub job: String,
    /// CI's result for the job, as CI words it, such as `failure`.
    pub ci: String,
    /// Whether vibecheck's run there passed every step.
    pub vc_passed: bool,
    pub why: String,
}

/// The plan for a CI job name, and whether this name is the matrix
/// combination vibecheck runs.
fn plan_for<'a>(plans: &'a [JobPlan], workflow: &str, name: &str) -> Option<(&'a JobPlan, bool)> {
    let mine = || plans.iter().filter(|p| p.workflow == workflow);
    mine()
        .find(|p| p.ci_name == name)
        .map(|p| (p, true))
        .or_else(|| mine().find(|p| p.is_other_combo(name)).map(|p| (p, false)))
}

fn outcome(conclusion: Option<&str>) -> Option<Outcome> {
    match conclusion {
        Some("success") => Some(Outcome::Pass),
        Some("failure") => Some(Outcome::Fail),
        _ => None,
    }
}

/// Compares every job of one CI run with the vibecheck run of its code.
pub fn compare(s: &Sample) -> (Vec<Comparison>, Vec<Skipped>) {
    let mut done = Vec::new();
    let mut skipped = Vec::new();
    for job in s.jobs {
        match compare_job(s, job) {
            Some(Ok(c)) => done.push(c),
            Some(Err(why)) => skipped.push(Skipped {
                commit: s.run.head_sha.clone(),
                workflow: s.run.workflow_path.clone(),
                job: job.name.clone(),
                ci: job
                    .conclusion
                    .clone()
                    .unwrap_or_else(|| "did not finish".into()),
                vc_passed: s.vc.steps.iter().all(|v| v.ok),
                why,
            }),
            None => {}
        }
    }
    (done, skipped)
}

/// The version a toolchain check wants, from its `CI uses ...` message.
fn wanted_version(t: &crate::translate::Translated) -> String {
    t.command
        .split("CI uses ")
        .nth(1)
        .unwrap_or("")
        .split('"')
        .next()
        .unwrap_or("")
        .to_string()
}

enum Recorded {
    Same,
    Other(String),
    Unknown,
}

/// What the run recorded of the toolchain a version check `t` wants, such
/// as node 22: the same version, another, or nothing, which is unknown and
/// never the same.
fn recorded(vc: &VcRun, t: &crate::translate::Translated) -> Recorded {
    let wanted = wanted_version(t);
    let Some((tool, version)) = wanted.split_once(' ') else {
        return Recorded::Unknown;
    };
    let Some((_, line)) = vc.tools.iter().find(|(k, _)| k == tool) else {
        return Recorded::Unknown;
    };
    // "v26.13.1", "Python 3.13.5", "go version go1.22.0 linux/amd64",
    // "Elixir 1.18.3 (compiled with Erlang/OTP 27)": the first word that,
    // without a leading v or go, starts with a digit.
    let Some(got) = line
        .split_whitespace()
        .map(|w| w.trim_start_matches("go").trim_start_matches('v'))
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
    else {
        return Recorded::Unknown;
    };
    if got == version || got.starts_with(&format!("{version}.")) {
        Recorded::Same
    } else {
        Recorded::Other(format!("{tool} {got}"))
    }
}

/// Why a failed vibecheck step of `ix` says nothing about CI's code, when
/// one does: it could not start a command, or it failed on the
/// vibecheck.toml a replay added to CI's commit.
/// The kind a repo gives a check that reads data from outside the code.
pub const TIME_DEPENDENT: &str = "time-dependent";

/// Checks that read data from outside the code, today's: security
/// advisories, mostly. On a replay of older code they check that code
/// against today's data, not the data CI had then.
const TODAYS_DATA: &[&str] = &[
    "mix hex.audit",
    "mix deps.audit",
    "npm audit",
    "pnpm audit",
    "yarn audit",
    "yarn npm audit",
    "bun audit",
    "cargo audit",
    "cargo deny",
    "pip-audit",
    "bundle audit",
    "bundler-audit",
    "govulncheck",
    "osv-scanner",
    "safety check",
];

/// The check reads today's data: a command adopt knows does, or one the
/// repo marked `kind = "time-dependent"`.
pub fn reads_todays_data(command: &str, kind: &str) -> bool {
    let c = crate::translate::norm(command);
    kind == TIME_DEPENDENT
        || TODAYS_DATA.iter().any(|t| {
            c.match_indices(t).any(|(i, _)| {
                let before = c[..i].chars().last();
                let after = c[i + t.len()..].chars().next();
                before.is_none_or(|b| matches!(b, ' ' | '(' | '\'' | '"' | ';' | '&' | '|'))
                    && after.is_none_or(|a| !(a.is_ascii_alphanumeric() || a == '-' || a == '_'))
            })
        })
}

const TODAYS_DATA_WHY: &str = "reads data from outside the code, such as today's security advisories, so a replay checks old code against today's data, not what CI had then; its result there says nothing about the code (adopt knows such checks by their command; mark another with kind = \"time-dependent\" in vibecheck.toml)";

/// Why a failed vibecheck step of a replay says nothing about CI's old
/// code, on its own: it reads today's data, runs more than CI's step ran
/// at that commit, or met a database newer code shaped. Such a step is
/// left out and the rest of the run compared.
fn replay_cannot_tell(
    vc: &VcRun,
    ix: &[usize],
    t: &crate::translate::Translated,
) -> Option<String> {
    if !vc.replay {
        return None;
    }
    let failed = || ix.iter().map(|i| &vc.steps[*i]).filter(|v| !v.ok);
    let first = |v: &VcStep| v.command.lines().next().unwrap_or("").to_string();
    if let Some(v) = failed().find(|v| reads_todays_data(&v.command, &v.kind)) {
        return Some(format!("`{}`, which {TODAYS_DATA_WHY}", first(v)));
    }
    if let Some(v) = failed().find(|v| crate::translate::runs_more(&v.command, t)) {
        return Some(format!(
            "`{}`, which runs more than CI's step ran at that commit (`{}`), so its failure may be in what was added since",
            first(v),
            t.script.lines().next().unwrap_or("")
        ));
    }
    let (v, line) = failed().find_map(|v| v.schema_drift.as_deref().map(|l| (v, l)))?;
    Some(format!(
        "`{}`, which failed on a database this machine's newer code shaped (its log: `{line}`); give each replay a database of its own to compare it",
        first(v)
    ))
}

fn not_the_codes_failure(vc: &VcRun, ix: &[usize], first: &str) -> Option<String> {
    let failed = || ix.iter().map(|i| &vc.steps[*i]).filter(|v| !v.ok);
    if let Some(v) = failed().find(|v| could_not_start(v)) {
        let why = v
            .missing
            .clone()
            .unwrap_or_else(|| format!("exit {}", v.exit_code.unwrap_or(127)));
        return Some(format!(
            "vibecheck's `{}` could not start a command there ({why}: missing on this machine), so its failure says nothing about the code",
            v.command.lines().next().unwrap_or("")
        ));
    }
    let line = failed()
        .find_map(|v| v.names_config.as_deref())
        .filter(|_| vc.replay)?;
    Some(format!(
        "vibecheck's `{first}` failed on vibecheck.toml, the file a replay adds to CI's commit (its log: `{line}`), so CI's run never had it to fail on. vibecheck adopt puts the license header this repo's own top-level files share on the files it writes; it found none that this check accepts, so add the one it wants to vibecheck.toml before committing it"
    ))
}

/// The CI scripts whose vibecheck steps failed, with their step numbers,
/// or why the run cannot be compared. A run whose setup failed, or where a step could not start
/// because a tool was missing, says nothing about the code: it is never
/// a failure both caught, nor a disagreement.
/// Why a failed step is not a check failing on the code: a toolchain
/// version check, a setup step, or files another job persists.
fn not_a_check_failure(
    fate: &Fate,
    t: &crate::translate::Translated,
    first: &str,
) -> Option<String> {
    if crate::translate::optional(t) {
        return Some(format!(
            "this machine did not have the toolchain CI used there ({})",
            wanted_version(t)
        ));
    }
    if matches!(fate, Fate::Setup(_)) {
        return Some(format!(
            "vibecheck failed setting up there (`{first}`), so its checks say nothing about that code"
        ));
    }
    (t.kind == crate::translate::WORKSPACE_KIND).then(|| {
        "vibecheck's run there did not have the files an earlier job persists, so its checks say nothing about that code".into()
    })
}

/// What vibecheck's run shows for a job: the steps it failed, and the
/// steps a replay left out, each with its step number.
struct Side {
    failed: Vec<(usize, String, String)>,
    left_out: Vec<(usize, String, String)>,
}

fn vibecheck_side(plan: &JobPlan, vc: &VcRun) -> Result<Side, String> {
    if let Some(s) = vc.steps.iter().find(|s| s.setup && !s.ok) {
        return Err(format!(
            "vibecheck's setup failed there (`{}`), so its checks say nothing about that code",
            s.command.lines().next().unwrap_or("")
        ));
    }
    let mut failed = Vec::new();
    let mut left_out = Vec::new();
    // Toolchain versions CI pinned that vibecheck's run did not check.
    let mut unshown = Vec::new();
    let commands: Vec<&str> = vc.steps.iter().map(|v| v.command.as_str()).collect();
    for (step, t) in plan.translated() {
        let first = t.script.lines().next().unwrap_or("");
        match crate::translate::run_by(&commands, t) {
            Some(ix) if ix.iter().any(|i| !vc.steps[*i].ok) => {
                if let Some(why) = replay_cannot_tell(vc, &ix, t) {
                    left_out.push((step.number, step.display.clone(), why));
                    continue;
                }
                if let Some(why) = not_the_codes_failure(vc, &ix, first) {
                    return Err(why);
                }
                if let Some(why) = not_a_check_failure(&step.fate, t, first) {
                    return Err(why);
                }
                failed.push((step.number, step.display.clone(), format!("`{first}`")));
            }
            Some(_) => {}
            None if crate::translate::other_version(&commands, t).is_some() => {
                return Err(format!(
                    "vibecheck's run there checked another version than this job's ({})",
                    wanted_version(t)
                ));
            }
            None if crate::translate::optional(t) => match recorded(vc, t) {
                Recorded::Same => {}
                Recorded::Other(v) => {
                    return Err(format!(
                        "vibecheck's run there used {v}, and this job uses {}",
                        wanted_version(t)
                    ))
                }
                Recorded::Unknown => unshown.push(wanted_version(t)),
            },
            // A setup step vibecheck did differently cannot make the two
            // agree falsely: a CI failure there is one vibecheck did not
            // have at that step, so the run reads as a disagreement.
            None if matches!(step.fate, Fate::Setup(_)) => {}
            None => {
                return Err(format!(
                    "vibecheck's run there has no step that runs `{first}`"
                ))
            }
        }
    }
    // A vibecheck failure on a toolchain CI pinned but vibecheck's run did
    // not check may be the toolchain's, not the code's: neither a failure
    // both caught nor a disagreement. CI failing where vibecheck passed
    // stays a disagreement.
    if !failed.is_empty() && !unshown.is_empty() {
        return Err(format!(
            "CI used {} there, and vibecheck's run does not show it used the same (a check of that version would)",
            unshown.join(", ")
        ));
    }
    Ok(Side { failed, left_out })
}

/// One job: `None` for a job that stays in CI anyway, `Err` with the
/// reason it was not compared.
fn compare_job(s: &Sample, job: &CiJob) -> Option<Result<Comparison, String>> {
    let Some((plan, first)) = plan_for(s.plans, &s.run.workflow_path, &job.name) else {
        return Some(Err("the workflow at this commit has no such job".into()));
    };
    if !first {
        return Some(Err(
            "vibecheck runs only the first matrix combination".into()
        ));
    }
    if plan.role != Role::MergeCheck {
        return None;
    }
    let Some(ci) = outcome(job.conclusion.as_deref()) else {
        let c = job.conclusion.as_deref().unwrap_or("did not finish");
        return Some(Err(format!("CI's job {c}")));
    };
    let gaps = plan.gaps();
    if !gaps.is_empty() {
        return Some(Err(format!("not mirrored there: {}", gaps.join("; "))));
    }
    let mut side = match vibecheck_side(plan, s.vc) {
        Ok(f) => f,
        Err(why) => return Some(Err(why)),
    };
    let vc_fail = std::mem::take(&mut side.failed);
    let (ci_failed_step, hit) = where_ci_failed(job, plan);
    // CI failed at a step the replay left out: what it caught there can't
    // be compared, nor what it never ran after it.
    let left = side
        .left_out
        .iter()
        .find(|(n, d, _)| ci == Outcome::Fail && (ci_failed_step.is_none() || hit(*n, d)));
    if let Some((_, _, why)) = left {
        let at = failed_at(job, plan);
        return Some(Err(format!(
            "CI failed at {at}, and vibecheck's replay left out {why}"
        )));
    }
    let vc = if vc_fail.is_empty() {
        Outcome::Pass
    } else {
        Outcome::Fail
    };
    if let Some(why) = ci_failed_off_the_checks(job, plan, vc_fail.is_empty()) {
        return Some(Err(why));
    }
    let same_failure =
        ci == Outcome::Fail && vc == Outcome::Fail && vc_fail.iter().any(|(m, d, _)| hit(*m, d));
    if ci == Outcome::Fail && vc == Outcome::Fail && !same_failure {
        if let Some(why) = failed_apart(job, plan, ci_failed_step, &vc_fail) {
            return Some(Err(why));
        }
    }
    let vc_fail: Vec<String> = vc_fail.into_iter().map(|(_, _, s)| s).collect();
    let detail = if ci == vc && (ci == Outcome::Pass || same_failure) {
        String::new()
    } else {
        apart(ci, &failed_at(job, plan), &vc_fail)
    };
    Some(Ok(Comparison {
        commit: s.run.head_sha.clone(),
        workflow: s.run.workflow_path.clone(),
        job: job.name.clone(),
        ci,
        vc,
        ci_url: job.url.clone(),
        vc_source: s.vc.source.clone(),
        replay: s.vc.replay,
        same_failure,
        detail,
        left_out: side.left_out.into_iter().map(|(_, _, why)| why).collect(),
    }))
}

/// What each side failed at, for a run where they disagree.
fn apart(ci: Outcome, ci_at: &str, vc_fail: &[String]) -> String {
    match (ci, vc_fail.is_empty()) {
        (Outcome::Fail, false) => format!(
            "both failed, but not at the same step: CI at {ci_at}, vibecheck at {}",
            vc_fail.join(", ")
        ),
        (Outcome::Fail, true) => {
            format!("CI failed at {ci_at}; vibecheck passed every step it mirrors")
        }
        _ => format!("vibecheck failed {}; CI passed", vc_fail.join(", ")),
    }
}

/// Why a run where both failed, at different steps, is not compared, or
/// `None` when it contradicts CI. GitHub stops a job at its failing step:
/// vibecheck failing a step before it, or passing that step itself,
/// contradicts CI; else each failed where the other never ran.
fn failed_apart(
    job: &CiJob,
    plan: &JobPlan,
    ci_step: Option<usize>,
    vc_fail: &[(usize, String, String)],
) -> Option<String> {
    let earlier = ci_step.is_some_and(|n| vc_fail.iter().any(|(m, _, _)| *m < n));
    let checked = ci_step.is_some_and(|n| {
        plan.steps
            .iter()
            .any(|p| p.number == n && matches!(p.fate, Fate::Check(_)))
    });
    (!earlier && !checked).then(|| {
        format!(
            "both failed at different steps: CI at {}, vibecheck at {}, which CI never reached there, so it is neither agreement nor a failure both caught",
            failed_at(job, plan),
            vc_fail.iter().map(|(_, _, s)| s.as_str()).collect::<Vec<_>>().join(", ")
        )
    })
}

/// The parts of the step CI's job failed at: one, or one per line a
/// step hands a runner script.
fn failed_parts<'a>(job: &CiJob, plan: &'a JobPlan) -> Vec<&'a StepPlan> {
    let n = failed_step(job, plan).map_or(0, |(n, _)| n);
    plan.steps
        .iter()
        .filter(|p| n > 0 && p.number == n)
        .collect()
}

fn is_check(p: &&StepPlan) -> bool {
    matches!(p.fate, Fate::Check(_))
}

/// The step CI failed at, and whether a vibecheck step (its number and
/// name) is a part of it CI failed: of a step running several commands
/// side by side, the ones its log names, else all of them.
fn where_ci_failed<'a>(
    job: &CiJob,
    plan: &'a JobPlan,
) -> (Option<usize>, impl Fn(usize, &str) -> bool + 'a) {
    let step = failed_step(job, plan).map(|(n, _)| n).filter(|n| *n > 0);
    let parts = ci_parts(job, plan).0;
    let hit = move |n: usize, d: &str| step == Some(n) && parts.iter().any(|p| p.display == d);
    (step, hit)
}

/// The label a part of a step goes by in CI's log, such as `formatting`
/// for "Run checks in parallel / Formatting".
fn label(p: &StepPlan) -> String {
    p.display
        .rsplit(" / ")
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase()
}

/// Whether CI's log says this part failed: a runner script prints
/// `FAILED <label>` for each command that failed.
fn named_failed(job: &CiJob, p: &StepPlan) -> bool {
    let l = label(p);
    let pat = format!("failed {l}");
    !l.is_empty()
        && job.failed_lines.iter().any(|f| {
            f.match_indices(&pat).any(|(i, _)| {
                f[i + pat.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric())
            })
        })
}

/// The parts of the step CI failed at that it failed: of a step running
/// several commands side by side, the ones its log names as failed, and
/// whether the log narrowed them; else every part.
fn ci_parts<'a>(job: &CiJob, plan: &'a JobPlan) -> (Vec<&'a StepPlan>, bool) {
    let parts = failed_parts(job, plan);
    if parts.len() < 2 {
        return (parts, false);
    }
    let named: Vec<&StepPlan> = parts
        .iter()
        .copied()
        .filter(|p| named_failed(job, p))
        .collect();
    if named.is_empty() {
        (parts, false)
    } else {
        (named, true)
    }
}

/// CI's job failed at a step running several commands side by side, one
/// of them a check: only its log tells which failed.
pub fn needs_ci_log(job: &CiJob, plan: &JobPlan) -> bool {
    let parts = failed_parts(job, plan);
    parts.len() > 1 && parts.iter().any(is_check)
}

/// Why a run where CI failed and vibecheck passed says nothing either
/// way: CI failed at a step that is no check vibecheck runs, such as one
/// setting up CI's own machine, or, at a step running several commands,
/// its log names only setup parts as failing. `None` when CI may have
/// failed at a check: then vibecheck passing it contradicts CI.
fn ci_failed_off_the_checks(job: &CiJob, plan: &JobPlan, vc_passed: bool) -> Option<String> {
    if !vc_passed || job.conclusion.as_deref() != Some("failure") {
        return None;
    }
    let (parts, narrowed) = ci_parts(job, plan);
    if parts.is_empty() || parts.iter().any(is_check) {
        return None;
    }
    let what = if narrowed {
        "whose log names only setup parts as failed, none a check vibecheck runs"
    } else {
        "no check vibecheck runs"
    };
    Some(format!(
        "CI failed at {}, {what}; vibecheck passed every check it mirrors, so the run counts neither way",
        failed_at(job, plan)
    ))
}

/// CI's job failed at a step vibecheck runs as a check, so a replay of it
/// can show a failure both caught. A failure on CI's own machine, before
/// any check ran, never can.
pub fn failed_at_a_check(job: &CiJob, plan: &JobPlan) -> bool {
    failed_step(job, plan).is_some_and(|(n, _)| {
        n > 0
            && plan
                .steps
                .iter()
                .any(|p| p.number == n && matches!(p.fate, Fate::Check(_)))
    })
}

/// The step CI's job failed at, as the job's own step number and the name
/// CI gave it. GitHub numbers it; GitLab and CircleCI name the command or
/// step instead, and it is the one step of the job that name matches, or
/// 0 when none or several do.
fn failed_step<'a>(job: &'a CiJob, plan: &JobPlan) -> Option<(usize, &'a str)> {
    let st = job
        .steps
        .iter()
        .find(|st| st.conclusion.as_deref() == Some("failure"))?;
    if st.number > 0 {
        return Some((st.number, &st.name));
    }
    let name = st.name.trim();
    let first = name.lines().next().unwrap_or("").trim();
    let hits: Vec<usize> = plan
        .steps
        .iter()
        .filter(|p| {
            p.display.trim() == name
                || matches!(&p.fate, Fate::Check(t) | Fate::Setup(t)
                    if t.script.lines().any(|l| l.trim() == first))
        })
        .map(|p| p.number)
        .collect();
    Some((if hits.len() == 1 { hits[0] } else { 0 }, &st.name))
}

/// The CI step that failed, and what vibecheck does with it.
fn failed_at(job: &CiJob, plan: &JobPlan) -> String {
    let Some((number, name)) = failed_step(job, plan) else {
        return "a step CI did not name".into();
    };
    let fate = plan
        .steps
        .iter()
        .find(|p| number > 0 && p.number == number)
        .map(|p| &p.fate);
    let what = match fate {
        Some(Fate::Machine(_)) => " (a step vibecheck assumes of this machine)",
        Some(Fate::Speed(_) | Fate::Outside(_) | Fate::Checkout) => {
            " (a step vibecheck leaves out)"
        }
        _ => "",
    };
    let (parts, narrowed) = ci_parts(job, plan);
    if narrowed {
        let labels: Vec<&str> = parts
            .iter()
            .map(|p| p.display.rsplit(" / ").next().unwrap_or(""))
            .collect();
        return format!("\"{name} / {}\"{what}", labels.join(", "));
    }
    format!("\"{name}\"{what}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// Mirrored, enough runs agree including a failure both caught, none disagree.
    Safe,
    /// Mirrored, nothing disagrees, but not enough evidence yet.
    NotYet,
    /// At least one run disagrees.
    Disagrees,
    /// Some step is not mirrored; the reasons say which.
    NotMirrored(Vec<String>),
    /// Stays in CI.
    Keep(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobReport {
    pub workflow: String,
    /// The check name branch protection uses.
    pub job: String,
    pub verdict: Verdict,
    pub agree: usize,
    /// Agreeing runs where both failed.
    pub agree_fail: usize,
    pub need: usize,
    pub disagree: Vec<Comparison>,
    pub latest: Option<Comparison>,
    pub skipped: usize,
    /// The most common reason runs were not compared.
    pub skipped_why: Option<String>,
    /// Every run, compared or not, newest first, so each can be checked.
    pub compared: Vec<Comparison>,
    pub not_compared: Vec<Skipped>,
    pub notes: Vec<String>,
}

/// Each job's verdict from the comparisons, newest first, and the gaps
/// between today's workflow and today's vibecheck.toml.
pub fn verdicts(
    plans: &[JobPlan],
    config_gaps: &dyn Fn(&JobPlan) -> Vec<String>,
    comparisons: &[Comparison],
    skipped: &[Skipped],
    need: usize,
) -> Vec<JobReport> {
    let mut out = Vec::new();
    for p in plans {
        let name = p.ci_name.clone();
        let mine: Vec<&Comparison> = comparisons
            .iter()
            .filter(|c| c.workflow == p.workflow && c.job == name)
            .collect();
        let skips: Vec<&Skipped> = skipped
            .iter()
            .filter(|s| s.workflow == p.workflow && s.job == name)
            .collect();
        let agree = mine.iter().filter(|c| c.agrees()).count();
        let agree_fail = mine.iter().filter(|c| c.same_failure).count();
        let disagree: Vec<Comparison> = mine
            .iter()
            .filter(|c| !c.agrees())
            .map(|c| (*c).clone())
            .collect();
        let mut gaps = p.gaps();
        gaps.extend(config_gaps(p));
        let verdict = match &p.role {
            Role::Keep(why) => Verdict::Keep(why.clone()),
            Role::MergeCheck if !gaps.is_empty() => Verdict::NotMirrored(gaps),
            Role::MergeCheck if !disagree.is_empty() => Verdict::Disagrees,
            Role::MergeCheck if agree >= need && agree_fail > 0 => Verdict::Safe,
            Role::MergeCheck => Verdict::NotYet,
        };
        let mut notes = p.notes.clone();
        let left: Vec<&Comparison> = mine
            .iter()
            .copied()
            .filter(|c| !c.left_out.is_empty())
            .collect();
        if let Some(why) = most_common(
            left.iter()
                .flat_map(|c| c.left_out.iter().map(String::as_str)),
        ) {
            notes.push(format!(
                "{} compared {} left a step out, its result there saying nothing about the code; most often {why}",
                left.len(),
                if left.len() == 1 { "run" } else { "runs" }
            ));
        }
        if p.combos > 1 {
            notes.push(format!(
                "its other {} matrix combinations stay in CI",
                p.combos - 1
            ));
        }
        out.push(JobReport {
            workflow: p.workflow.clone(),
            job: name,
            verdict,
            agree,
            agree_fail,
            need,
            disagree,
            latest: mine.first().map(|c| (*c).clone()),
            skipped: skips.len(),
            skipped_why: most_common(skips.iter().map(|s| s.why.as_str())),
            compared: mine.iter().map(|c| (*c).clone()).collect(),
            not_compared: skips.iter().map(|s| (*s).clone()).collect(),
            notes,
        });
    }
    out
}

fn most_common<'a>(whys: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for w in whys {
        match counts.iter_mut().find(|(x, _)| *x == w) {
            Some(c) => c.1 += 1,
            None => counts.push((w, 1)),
        }
    }
    counts
        .iter()
        .max_by_key(|(_, n)| *n)
        .map(|(w, _)| (*w).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::CiStepResult;
    use crate::translate::plan;
    use crate::workflow::read;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    fn setup() -> (Vec<JobPlan>, CiRun) {
        let src = "on: push\njobs:\n  test:\n    name: Test\n    steps:\n      - uses: actions/checkout@v4\n\
                   \x20     - run: sudo ./certs.sh\n      - run: npm ci\n      - run: npm test\n";
        let plans = plan(
            &[read(".github/workflows/ci.yml", src).unwrap()],
            &|_| None,
            &[],
        );
        let run = CiRun {
            forge: crate::github::Forge::GitHub,
            id: 1,
            key: "1".into(),
            name: "CI".into(),
            workflow_path: ".github/workflows/ci.yml".into(),
            event: "push".into(),
            head_sha: SHA.into(),
            conclusion: Some("failure".into()),
            attempt: 1,
            url: String::new(),
        };
        (plans, run)
    }

    fn job(conclusion: &str, failed_step: Option<usize>) -> CiJob {
        CiJob {
            name: "Test".into(),
            conclusion: Some(conclusion.into()),
            url: "https://github.com/o/r/actions/runs/1/job/2".into(),
            steps: (1..=5)
                .map(|n| CiStepResult {
                    number: n,
                    name: format!("step {n}"),
                    conclusion: Some(
                        if Some(n) == failed_step {
                            "failure"
                        } else {
                            "success"
                        }
                        .into(),
                    ),
                })
                .collect(),
            failed_lines: Vec::new(),
        }
    }

    fn vc(test_ok: bool) -> VcRun {
        VcRun {
            tools: Vec::new(),
            source: "b".into(),
            replay: false,
            steps: vec![
                VcStep {
                    kind: String::new(),
                    command: "export CI=true && npm ci".into(),
                    ok: true,
                    setup: false,
                    exit_code: Some(0),
                    missing: None,
                    names_config: None,
                    schema_drift: None,
                },
                VcStep {
                    kind: String::new(),
                    command: "export CI=true && npm test".into(),
                    ok: test_ok,
                    setup: false,
                    exit_code: Some(if test_ok { 0 } else { 1 }),
                    missing: None,
                    names_config: None,
                    schema_drift: None,
                },
            ],
        }
    }

    #[test]
    fn a_failure_vibecheck_missed_is_a_disagreement_naming_the_step() {
        let (plans, run) = setup();
        let jobs = [job("failure", Some(5))];
        let v = vc(true);
        let (c, _) = compare(&Sample {
            run: &run,
            jobs: &jobs,
            plans: &plans,
            vc: &v,
        });
        assert!(!c[0].agrees());
        assert!(
            c[0].detail
                .contains("CI failed at \"step 5\"; vibecheck passed"),
            "{}",
            c[0].detail
        );
        // CI failing while setting up its own machine (step 3) or
        // installing (step 4) counts neither way.
        for n in [3, 4] {
            let jobs = [job("failure", Some(n))];
            let (c, s) = compare(&Sample {
                run: &run,
                jobs: &jobs,
                plans: &plans,
                vc: &v,
            });
            assert!(c.is_empty(), "{c:?}");
            assert!(s[0].why.contains("counts neither way"), "{}", s[0].why);
        }
    }

    #[test]
    fn safe_needs_enough_agreement_and_one_shared_failure() {
        let (plans, run) = setup();
        let none = |_: &JobPlan| Vec::new();
        let mut all = Vec::new();
        for (ci, ok) in [("success", true); 4] {
            let jobs = [job(ci, None)];
            let v = vc(ok);
            all.extend(
                compare(&Sample {
                    run: &run,
                    jobs: &jobs,
                    plans: &plans,
                    vc: &v,
                })
                .0,
            );
        }
        let r = verdicts(&plans, &none, &all, &[], 4);
        assert_eq!(
            r[0].verdict,
            Verdict::NotYet,
            "passes alone never make it safe"
        );
        let jobs = [job("failure", Some(5))];
        let v = vc(false);
        all.extend(
            compare(&Sample {
                run: &run,
                jobs: &jobs,
                plans: &plans,
                vc: &v,
            })
            .0,
        );
        let r = verdicts(&plans, &none, &all, &[], 4);
        assert_eq!(
            (r[0].verdict.clone(), r[0].agree, r[0].agree_fail),
            (Verdict::Safe, 5, 1)
        );
        let jobs = [job("success", None)];
        let v = vc(false);
        all.extend(
            compare(&Sample {
                run: &run,
                jobs: &jobs,
                plans: &plans,
                vc: &v,
            })
            .0,
        );
        assert_eq!(
            verdicts(&plans, &none, &all, &[], 4)[0].verdict,
            Verdict::Disagrees
        );
        let gap = |_: &JobPlan| vec!["vibecheck.toml has no step that runs `npm test`".to_string()];
        assert!(matches!(
            verdicts(&plans, &gap, &all, &[], 4)[0].verdict,
            Verdict::NotMirrored(_)
        ));
    }

    #[test]
    fn a_run_on_another_toolchain_version_is_not_compared() {
        let src = "on: push\njobs:\n  test:\n    name: Test\n    steps:\n      - uses: actions/setup-node@v4\n\
                   \x20       with:\n          node-version: 22\n      - run: npm test\n";
        let plans = plan(
            &[read(".github/workflows/ci.yml", src).unwrap()],
            &|_| None,
            &[],
        );
        let (_, run) = setup();
        let node26 = plan(
            &[read(".github/workflows/ci.yml", &src.replace("22", "26")).unwrap()],
            &|_| None,
            &[],
        );
        let check26 = match &node26[0].steps[0].fate {
            crate::translate::Fate::Check(t) => t.command.clone(),
            other => panic!("{other:?}"),
        };
        let v = VcRun {
            tools: Vec::new(),
            source: "b".into(),
            replay: false,
            steps: vec![
                VcStep {
                    kind: String::new(),
                    command: check26,
                    ok: true,
                    setup: false,
                    exit_code: Some(0),
                    missing: None,
                    names_config: None,
                    schema_drift: None,
                },
                VcStep {
                    kind: String::new(),
                    command: "export CI=true && npm test".into(),
                    ok: true,
                    setup: false,
                    exit_code: Some(0),
                    missing: None,
                    names_config: None,
                    schema_drift: None,
                },
            ],
        };
        let jobs = [job("success", None)];
        let (c, s) = compare(&Sample {
            run: &run,
            jobs: &jobs,
            plans: &plans,
            vc: &v,
        });
        assert!(c.is_empty(), "compared across node versions: {c:?}");
        assert!(s[0].why.contains("another version"), "{}", s[0].why);
        // A hand-written vibecheck.toml with no version check at all is compared.
        let v = VcRun {
            steps: v.steps[1..].to_vec(),
            ..v
        };
        assert_eq!(
            compare(&Sample {
                run: &run,
                jobs: &jobs,
                plans: &plans,
                vc: &v
            })
            .0
            .len(),
            1
        );
    }

    #[test]
    fn a_failure_counts_on_a_pinned_toolchain_only_when_its_version_was_checked() {
        let src = "on: push\njobs:\n  test:\n    name: Test\n    steps:\n      - uses: erlef/setup-beam@v1\n\
                   \x20       with:\n          elixir-version: '1.18.x'\n      - run: mix test\n";
        let plans = plan(
            &[read(".github/workflows/ci.yml", src).unwrap()],
            &|_| None,
            &[],
        );
        let crate::translate::Fate::Check(check) = &plans[0].steps[0].fate else {
            panic!("{:?}", plans[0].steps[0].fate)
        };
        let (_, run) = setup();
        // CI failed at `mix test` (GitHub's step 3).
        let jobs = [job("failure", Some(3))];
        let step = |command: &str, ok: bool| VcStep {
            kind: String::new(),
            command: command.into(),
            ok,
            setup: false,
            exit_code: Some(if ok { 0 } else { 1 }),
            missing: None,
            names_config: None,
            schema_drift: None,
        };
        let run_with = |steps: Vec<VcStep>| {
            compare(&Sample {
                run: &run,
                jobs: &jobs,
                plans: &plans,
                vc: &VcRun {
                    tools: Vec::new(),
                    source: "b".into(),
                    replay: true,
                    steps,
                },
            })
        };
        let (c, s) = run_with(vec![step("export CI=true && mix test", false)]);
        assert!(c.is_empty(), "counted on an unchecked Elixir: {c:?}");
        assert!(s[0].why.contains("CI used elixir 1.18"), "{}", s[0].why);
        let (c, _) = run_with(vec![
            step(&check.command, true),
            step("export CI=true && mix test", false),
        ]);
        assert!(c[0].same_failure, "{c:?}");
        // Another Elixir on this machine is not compared either.
        let (c, s) = run_with(vec![
            step(&check.command, false),
            step("export CI=true && mix test", false),
        ]);
        assert!(
            c.is_empty() && s[0].why.contains("did not have the toolchain"),
            "{s:?}"
        );
    }

    #[test]
    fn a_run_without_another_jobs_files_is_not_compared() {
        let src = "version: 2.1\njobs:\n  build:\n    docker:\n      - image: x\n    steps:\n      - run: make out\n\
                   \x20     - persist_to_workspace:\n          root: .\n          paths: [out]\n\
                   \x20 site:\n    docker:\n      - image: x\n    steps:\n      - attach_workspace:\n          at: .\n\
                   \x20     - run: test -f out/x\nworkflows:\n  ci:\n    jobs:\n      - build\n      - site:\n          requires: [build]\n";
        let w = crate::other_ci::read_circleci(".circleci/config.yml", src).unwrap();
        let plans = plan(&[w], &|_| None, &[]);
        let site = plans.iter().find(|p| p.job_id == "site").unwrap();
        let commands: Vec<String> = site.translated().map(|(_, t)| t.command.clone()).collect();
        let (_, run) = setup();
        let run = CiRun {
            workflow_path: ".circleci/config.yml".into(),
            ..run
        };
        let jobs = [CiJob {
            name: site.display.clone(),
            ..job("success", None)
        }];
        let v = VcRun {
            tools: Vec::new(),
            source: "b".into(),
            replay: false,
            steps: commands
                .iter()
                .map(|c| VcStep {
                    kind: String::new(),
                    command: c.clone(),
                    ok: false,
                    setup: false,
                    exit_code: Some(1),
                    missing: None,
                    names_config: None,
                    schema_drift: None,
                })
                .collect(),
        };
        let (c, s) = compare(&Sample {
            run: &run,
            jobs: &jobs,
            plans: &plans,
            vc: &v,
        });
        assert_eq!(commands.len(), 2, "{commands:?}");
        assert!(c.iter().all(|c| c.job != site.display), "{c:?}");
        assert!(
            s.iter().any(|s| s
                .why
                .contains("did not have the files an earlier job persists")),
            "{:?}",
            s.iter().map(|s| &s.why).collect::<Vec<_>>()
        );
    }

    #[test]
    fn a_recorded_version_matches_only_the_version_pinned() {
        let wants = |tool: &str, v: &str| crate::translate::Translated {
            kind: "environment".into(),
            command: format!("v=$(x) && echo \"CI uses {tool} {v}\"; exit 1"),
            script: String::new(),
            timeout_secs: None,
            required: true,
        };
        let run = |tools: &[(&str, &str)]| VcRun {
            tools: tools
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            source: String::new(),
            replay: false,
            steps: Vec::new(),
        };
        let go = run(&[("go", "go version go1.22.0 linux/amd64")]);
        let ex = run(&[("elixir", "Elixir 1.18.3 (compiled with Erlang/OTP 27)")]);
        let py = run(&[("python3", "Python 3.13.5")]);
        assert!(matches!(
            recorded(&go, &wants("go", "1.22")),
            Recorded::Same
        ));
        assert!(matches!(
            recorded(&ex, &wants("elixir", "1.18")),
            Recorded::Same
        ));
        assert!(
            matches!(recorded(&py, &wants("python3", "3.1")), Recorded::Other(v) if v == "python3 3.13.5")
        );
        assert!(matches!(
            recorded(&py, &wants("node", "22")),
            Recorded::Unknown
        ));
    }

    #[test]
    fn a_run_missing_a_step_is_not_compared() {
        let (plans, run) = setup();
        let jobs = [job("success", None)];
        let mut v = vc(true);
        v.steps.pop();
        let (c, s) = compare(&Sample {
            run: &run,
            jobs: &jobs,
            plans: &plans,
            vc: &v,
        });
        assert!(c.is_empty());
        assert!(s[0].why.contains("npm test"));
    }
}
