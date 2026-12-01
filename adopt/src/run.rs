//! `vibecheck adopt`: from a repo's CI to vibecheck in one command. It
//! reads `.github/workflows/`, writes what is missing (vibecheck.toml,
//! claims.toml, a section of AGENTS.md, and with `--gate` the merge-gate
//! workflow), optionally replays CI's recent commits through vibecheck, and
//! compares the two on the same code, job by job.

use std::path::{Path, PathBuf};

use vibecheck_core::bundle::{succeeded, Attestation, BUNDLE_FILE};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::flow::evidence::{self, Context, Reach};
use vibecheck_core::flow::verify::{self, VerifyArgs};
use vibecheck_core::flow::{internal, load_trust, stopped, Exit, Stop, EXIT_PASS};
use vibecheck_core::keys::Trust;
use vibecheck_core::limits::{MAX_BUNDLE_BYTES, MAX_CONFIG_BYTES, MAX_LOG_READ_BYTES};
use vibecheck_core::screen::{screen, Style};
use vibecheck_core::traits::World;
use vibecheck_core::validate::check_bundle;

use crate::agents;
use crate::ci_results::Source;
use crate::compare::{self, Comparison, Skipped, VcRun, VcStep};
use crate::github::{self, CiJob, CiRun, Forge};
use crate::limits::{
    MAX_AGENTS_BYTES, MAX_COMPARED_RUNS, MAX_HEADER_SOURCE_BYTES, MAX_TOP_LEVEL_FILES,
    MAX_WORKFLOWS, MAX_WORKFLOW_BYTES,
};
use crate::replay_db;
use crate::report::{self, Adoption, Github};
use crate::traits::Host;
use crate::translate::{self, Fate, JobPlan, Role};
use crate::workflow::{self, Workflow};

pub const WORKFLOWS_DIR: &str = ".github/workflows";
pub const REPLAY_DIR: &str = ".vibecheck/adopt";
const GATE_FILE: &str = ".github/workflows/vibecheck.yml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdoptArgs {
    /// `owner/name` on github.com; default from the remote.
    pub repo: Option<String>,
    /// CI commits to run vibecheck on now, failures first.
    pub replay: usize,
    /// Commits to replay first, by their full id: each CI is asked for its
    /// runs of exactly that commit, so a failure older than the runs read
    /// can be compared.
    pub commits: Vec<String>,
    /// Replay the `commits` again even when a replay of each with this
    /// vibecheck.toml is kept, such as after resetting a test database.
    pub again: bool,
    /// Agreeing runs a job needs.
    pub need: usize,
    /// CI runs to read.
    pub runs: usize,
    pub gate: bool,
    /// Matrix values to run, such as `node-version=24.x`.
    pub matrix: Vec<(String, String)>,
    pub vibecheck_rev: Option<String>,
    pub github: bool,
    /// The branch merges go to; `None` asks GitHub, else `main`.
    pub main: Option<String>,
    pub json: bool,
    pub style: Style,
    pub platform: String,
    pub version: String,
}

impl AdoptArgs {
    fn main_branch(&self) -> &str {
        self.main.as_deref().unwrap_or("main")
    }
}

pub fn run(w: &World, host: &dyn Host, args: &AdoptArgs) -> Exit {
    match adopt(w, host, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

/// Workflows read, those that could not be with why, and the merge gate
/// `--gate` wrote, which is not a job to mirror.
struct OnDisk {
    read: Vec<Workflow>,
    unread: Vec<(String, String)>,
    gates: Vec<String>,
}

/// A workflow that checks vibecheck's evidence rather than the code: the
/// gate `vibecheck adopt --gate` writes, or any whose script runs
/// `vibecheck` as a command, as the github/vibecheck.yml template does.
/// Mirroring it would run vibecheck inside vibecheck.
fn checks_with_vibecheck(text: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim();
        if l == agents::GATE_MARK {
            return true;
        }
        let l = l
            .trim_start_matches("- ")
            .trim_start_matches("run:")
            .trim_start();
        l.split_whitespace()
            .find(|w| {
                !w.split_once('=').is_some_and(|(k, _)| {
                    !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
            })
            .is_some_and(|cmd| cmd == "vibecheck")
    })
}

/// Workflows on disk, each read or with the reason it could not be.
fn workflows_on_disk(w: &World, repo: &Path) -> Result<OnDisk, Stop> {
    let dir = repo.join(WORKFLOWS_DIR);
    let mut read = Vec::new();
    let mut unread = Vec::new();
    let mut gates = Vec::new();
    let names = if w.fs.exists(&dir).map_err(internal)? {
        w.fs.list_dir(&dir, MAX_WORKFLOWS).map_err(internal)?
    } else {
        Vec::new()
    };
    for name in names {
        if !(name.ends_with(".yml") || name.ends_with(".yaml")) {
            continue;
        }
        let rel = format!("{WORKFLOWS_DIR}/{name}");
        let text =
            w.fs.read(&dir.join(&name), MAX_WORKFLOW_BYTES)
                .and_then(|b| String::from_utf8(b).map_err(|_| "not UTF-8".to_string()));
        if text.as_deref().is_ok_and(checks_with_vibecheck) {
            gates.push(rel.clone());
        }
        match text.and_then(|t| workflow::read(&rel, &t)) {
            Ok(wf) => read.push(wf),
            Err(e) => unread.push((rel, e)),
        }
    }
    other_ci_on_disk(w, repo, &mut read, &mut unread)?;
    Ok(OnDisk {
        read,
        unread,
        gates,
    })
}

/// GitLab CI and CircleCI files, when the repo has them.
fn other_ci_on_disk(
    w: &World,
    repo: &Path,
    read: &mut Vec<workflow::Workflow>,
    unread: &mut Vec<(String, String)>,
) -> Result<(), Stop> {
    use crate::other_ci::{read_circleci, read_gitlab, CIRCLECI_FILES, GITLAB_FILE};
    let circle = CIRCLECI_FILES
        .iter()
        .find(|f| w.fs.exists(&repo.join(f)).unwrap_or(false));
    let files = [Some(GITLAB_FILE), circle.copied()];
    for rel in files.into_iter().flatten() {
        let path = repo.join(rel);
        if !w.fs.exists(&path).map_err(internal)? {
            continue;
        }
        let text =
            w.fs.read(&path, MAX_WORKFLOW_BYTES)
                .and_then(|b| String::from_utf8(b).map_err(|_| "not UTF-8".to_string()));
        let parsed = text.and_then(|t| {
            if rel == GITLAB_FILE {
                let file = |p: &str| {
                    w.fs.read(&repo.join(p), MAX_WORKFLOW_BYTES)
                        .ok()
                        .and_then(|b| String::from_utf8(b).ok())
                };
                read_gitlab(&t, &file)
            } else {
                read_circleci(rel, &t)
            }
        });
        match parsed {
            Ok(wf) => read.push(wf),
            Err(e) => unread.push((rel.to_string(), e)),
        }
    }
    Ok(())
}

/// Matrix values a vibecheck.toml written by adopt was made for.
fn remembered_matrix(config: Option<&str>) -> Vec<(String, String)> {
    config
        .unwrap_or("")
        .lines()
        .filter_map(|l| l.strip_prefix(crate::config::MATRIX_LINE))
        .filter_map(|kv| kv.trim().split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn action_on_disk(w: &World, repo: &Path, path: &str) -> Option<String> {
    w.fs.read(&repo.join(path), MAX_WORKFLOW_BYTES)
        .ok()
        .and_then(|b| String::from_utf8(b).ok())
}

fn action_at(w: &World, repo: &Path, commit: &str, path: &str) -> Option<String> {
    w.git
        .read_file_at(repo, commit, path, MAX_WORKFLOW_BYTES)
        .ok()
        .flatten()
        .and_then(|b| String::from_utf8(b).ok())
}

fn read_text(w: &World, path: &Path, max: u64) -> Result<Option<String>, Stop> {
    if !w.fs.exists(path).map_err(internal)? {
        return Ok(None);
    }
    let b = w.fs.read(path, max).map_err(internal)?;
    String::from_utf8(b)
        .map(Some)
        .map_err(|_| Stop::Usage(format!("{} is not UTF-8", path.display())))
}

/// vibecheck.toml as it is, written from CI when the repo has none.
/// The license header the repo's top-level `#`-comment files share, if any;
/// see `config::license_header`.
fn license_header(w: &World, repo: &Path) -> Result<Option<String>, Stop> {
    use crate::config::{HASH_COMMENT_EXTS, HASH_COMMENT_NAMES};
    let mut files = Vec::new();
    for name in w.fs.list_dir(repo, MAX_TOP_LEVEL_FILES).map_err(internal)? {
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        let hash = HASH_COMMENT_EXTS.contains(&ext)
            || HASH_COMMENT_NAMES.iter().any(|n| name.starts_with(n));
        if !hash || name == vibecheck_core::config::CONFIG_FILE || name == "claims.toml" {
            continue;
        }
        if let Ok(b) = w.fs.read(&repo.join(&name), MAX_HEADER_SOURCE_BYTES) {
            files.push((name, String::from_utf8_lossy(&b).into_owned()));
        }
    }
    Ok(crate::config::license_header(&files))
}

fn write_config(
    w: &World,
    repo: &Path,
    plans: &[JobPlan],
    matrix: &[(String, String)],
    lines: &mut Vec<String>,
    notes: &mut Vec<String>,
) -> Result<String, Stop> {
    let config_path = repo.join(vibecheck_core::config::CONFIG_FILE);
    if let Some(t) = read_text(w, &config_path, MAX_CONFIG_BYTES)? {
        lines.push("kept vibecheck.toml (already there; vibecheck adopt never rewrites it)".into());
        return Ok(t);
    }
    let r = crate::config::render(plans, matrix).map_err(internal)?;
    if r.checks == 0 {
        lines.push(
            if plans.is_empty() {
                "no CI jobs to copy checks from, so vibecheck.toml is a starter: replace its checks with this project's own".to_string()
            } else {
                "wrote no checks from CI: none of its merge checks' steps translate (each job above says why); vibecheck init's placeholder check fails until you replace it".to_string()
            },
        );
        return Ok(String::new());
    }
    let header = license_header(w, repo)?;
    let toml = format!("{}{}", header.as_deref().unwrap_or(""), r.toml);
    w.fs.write_atomic(&config_path, toml.as_bytes(), false)
        .map_err(internal)?;
    let n = |k: usize, one: &str| format!("{k} {one}{}", if k == 1 { "" } else { "s" });
    lines.push(format!(
        "wrote vibecheck.toml: {} and {}, from CI{}",
        n(r.setup, "setup step"),
        n(r.checks, "check"),
        if header.is_some() {
            ", with the license header this repo's files carry"
        } else {
            ""
        }
    ));
    notes.extend(r.dropped);
    notes.extend(r.conflicts);
    Ok(toml)
}

/// `vibecheck init`: keeps the config, ignores .vibecheck/ and makes the
/// signing key, so replays and verify work right after.
fn init(w: &World) -> Result<Vec<String>, Stop> {
    let init = vibecheck_core::flow::init::run(w);
    if init.code != EXIT_PASS {
        return Err(Stop::Internal("vibecheck init failed; see above".into()));
    }
    let mut lines = Vec::new();
    for l in init.stdout.lines() {
        if l.starts_with("added ") {
            lines.push(l.to_string());
        }
    }
    Ok(lines)
}

fn write_agents(w: &World, repo: &Path, plans: &[JobPlan], main: &str) -> Result<String, Stop> {
    // The checks' commands only: a setup step such as `npm install` is not
    // how the tests run.
    let config = read_text(
        w,
        &repo.join(vibecheck_core::config::CONFIG_FILE),
        MAX_CONFIG_BYTES,
    )?;
    let checks: Vec<String> = config
        .and_then(|t| vibecheck_core::config::parse(t.as_bytes()).ok())
        .map(|c| c.checks.iter().map(|s| s.run.clone()).collect())
        .unwrap_or_default();
    let agents_path = repo.join("AGENTS.md");
    let old = read_text(w, &agents_path, MAX_AGENTS_BYTES)?;
    // With no remote, the branch itself is the base agents name.
    let base = if w.git.remote_url(repo).map_err(internal)?.is_some() {
        format!("origin/{main}")
    } else {
        main.to_string()
    };
    // A repo whose own instructions already say how to check a change with
    // vibecheck gets only what they leave out, never a second copy.
    let missing = old
        .as_deref()
        .and_then(|t| agents::missing_topics(&agents::outside_section(t)));
    let section = match &missing {
        None => agents::agents_section(
            plans,
            &base,
            agents::test_command(plans, &checks).as_deref(),
        ),
        Some(m) if m.is_empty() => String::new(),
        Some(m) => agents::short_section(m, &base),
    };
    let new = match (old.as_deref(), section.is_empty()) {
        (Some(t), true) => agents::outside_section(t),
        _ => agents::upsert(old.as_deref(), &section).map_err(Stop::Usage)?,
    };
    let kept = old.as_deref() == Some(new.as_str());
    if let Some(m) = &missing {
        if !kept {
            w.fs.write_atomic(&agents_path, new.as_bytes(), false)
                .map_err(internal)?;
        }
        return Ok(if m.is_empty() {
            "kept AGENTS.md: its own instructions already say how to check a change with vibecheck and write a claim, so adopt adds nothing".into()
        } else {
            format!(
                "AGENTS.md already says how to check a change with vibecheck; adopt added only what it leaves out: {}",
                m.join(", ")
            )
        });
    }
    if kept {
        return Ok("kept AGENTS.md (its vibecheck section is current)".into());
    }
    w.fs.write_atomic(&agents_path, new.as_bytes(), false)
        .map_err(internal)?;
    Ok(if old.is_some() {
        "updated the vibecheck section of AGENTS.md: how agents check changes and write claims"
            .into()
    } else {
        "wrote AGENTS.md: how agents check changes and write claims".into()
    })
}

/// Writes the files a repo needs, never replacing one it already has
/// (AGENTS.md gets only its own section). Returns a line per file, and
/// the commands of vibecheck.toml as it now is.
fn write_files(
    w: &World,
    repo: &Path,
    plans: &[JobPlan],
    args: &AdoptArgs,
    notes: &mut Vec<String>,
) -> Result<(Vec<String>, Vec<String>), Stop> {
    let mut lines = Vec::new();
    let mut config_text = write_config(w, repo, plans, &args.matrix, &mut lines, notes)?;
    lines.extend(init(w)?);
    if config_text.is_empty() {
        let path = repo.join(vibecheck_core::config::CONFIG_FILE);
        config_text = read_text(w, &path, MAX_CONFIG_BYTES)?.unwrap_or_default();
    }
    let commands = match vibecheck_core::config::parse(config_text.as_bytes()) {
        Ok(c) => c.steps().map(|s| s.run.clone()).collect(),
        Err(e) => {
            // Shown with the files, and as adopt runs, not among CI's results.
            let line = format!("vibecheck.toml does not parse, so nothing counts as mirrored: {e}");
            w.proc.stderr_line(&format!("vibecheck adopt: {line}"));
            lines.push(line);
            Vec::new()
        }
    };
    Ok((lines, commands))
}

/// The starter claims.toml, the AGENTS.md section, and the gate workflow.
/// Written after any replay, which needs nothing uncommitted but
/// vibecheck.toml's own changes would block it.
fn write_guidance(
    w: &World,
    repo: &Path,
    plans: &[JobPlan],
    args: &AdoptArgs,
) -> Result<Vec<String>, Stop> {
    let mut lines = Vec::new();
    let claims_path = repo.join("claims.toml");
    if w.fs.exists(&claims_path).map_err(internal)? {
        lines.push("kept claims.toml (already there)".into());
    } else {
        let header = license_header(w, repo)?.unwrap_or_default();
        w.fs.write_atomic(
            &claims_path,
            format!("{header}{}", agents::claims_starter(plans)).as_bytes(),
            false,
        )
        .map_err(internal)?;
        lines.push("wrote claims.toml: no claims yet, and one example".into());
    }
    lines.push(write_agents(w, repo, plans, args.main_branch())?);
    if args.gate {
        lines.push(write_gate(w, repo, args)?);
    }
    Ok(lines)
}

fn write_gate(w: &World, repo: &Path, args: &AdoptArgs) -> Result<String, Stop> {
    let path = repo.join(GATE_FILE);
    if let Some(old) = read_text(w, &path, MAX_WORKFLOW_BYTES)? {
        if !old.lines().any(|l| l == agents::GATE_MARK) {
            return Ok(format!(
                "kept {GATE_FILE}: it is not one vibecheck adopt wrote"
            ));
        }
    }
    let claims = w.fs.exists(&repo.join("claims.toml")).map_err(internal)?;
    let header = license_header(w, repo)?.unwrap_or_default();
    let text = format!(
        "{header}{}",
        agents::gate_workflow(args.main_branch(), args.vibecheck_rev.as_deref(), claims)
    );
    w.fs.write_atomic(&path, text.as_bytes(), false)
        .map_err(internal)?;
    Ok(format!(
        "wrote {GATE_FILE}: the merge gate; it runs no tests, only checks vibecheck's evidence"
    ))
}

/// What the plans take from this machine, and what they leave out.
fn assumptions(plans: &[JobPlan]) -> (Vec<String>, Vec<String>) {
    let mut assumed: Vec<String> = Vec::new();
    let (mut checkout, mut speed, mut outside) = (0, 0, 0);
    for p in plans.iter().filter(|p| p.role == Role::MergeCheck) {
        let wf = p.workflow.rsplit('/').next().unwrap_or(&p.workflow);
        for s in &p.steps {
            match &s.fate {
                Fate::Machine(m) => {
                    let line = m.clone();
                    if !assumed.iter().any(|a| a.ends_with(&line)) {
                        assumed.push(format!("{wf} / {}: {line}", p.display));
                    }
                }
                Fate::Checkout => checkout += 1,
                Fate::Speed(_) => speed += 1,
                Fate::Outside(_) => outside += 1,
                _ => {}
            }
        }
        for n in p
            .notes
            .iter()
            .filter(|n| n.contains("services") || n.contains("container"))
        {
            assumed.push(format!("{wf} / {}: {n}", p.display));
        }
    }
    let mut left = Vec::new();
    for (n, what) in [
        (checkout, "checkout"),
        (speed, "cache"),
        (outside, "upload or report"),
    ] {
        if n > 0 {
            left.push(format!("{n} {what} step{}", if n == 1 { "" } else { "s" }));
        }
    }
    (assumed, left)
}

fn config_gaps(commands: &[String]) -> impl Fn(&JobPlan) -> Vec<String> + '_ {
    move |p: &JobPlan| {
        if p.role != Role::MergeCheck {
            return Vec::new();
        }
        let commands: Vec<&str> = commands.iter().map(String::as_str).collect();
        // As when comparing runs: a setup step done another way (often
        // inside the repo's own check) can only make the two disagree.
        p.translated()
            .filter(|(s, t)| {
                !matches!(s.fate, translate::Fate::Setup(_))
                    && translate::run_by(&commands, t).is_none()
                    && (!translate::optional(t) || translate::other_version(&commands, t).is_some())
            })
            .map(|(s, t)| {
                if translate::optional(t) {
                    return format!(
                        "step \"{}\": vibecheck.toml checks another version than this job's; pick this job's matrix values with --matrix, or change that check",
                        s.display
                    );
                }
                format!(
                    "step \"{}\": vibecheck.toml has no step that runs `{}`",
                    s.display,
                    t.script.lines().next().unwrap_or("")
                )
            })
            .collect()
    }
}

/// The repo's default branch on GitHub, when it can be read.
fn default_branch(w: &World, host: &dyn Host, repo: &Path, args: &AdoptArgs) -> Option<String> {
    if !args.github {
        return None;
    }
    let slug = slug_for(w, repo, args).ok().flatten()?;
    let v: serde_json::Value =
        serde_json::from_slice(&host.github(&format!("repos/{slug}")).ok()?).ok()?;
    let b = v["default_branch"].as_str()?;
    let plain = !b.is_empty()
        && b.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_./".contains(&c));
    plain.then(|| b.to_string())
}

/// The arguments with the main branch and matrix filled in: from the
/// flags, else GitHub's default branch and what vibecheck.toml remembers.
fn resolve(w: &World, host: &dyn Host, repo: &Path, args: &AdoptArgs) -> Result<AdoptArgs, Stop> {
    let main = args
        .main
        .clone()
        .or_else(|| default_branch(w, host, repo, args))
        .unwrap_or_else(|| "main".into());
    let config_now = read_text(
        w,
        &repo.join(vibecheck_core::config::CONFIG_FILE),
        MAX_CONFIG_BYTES,
    )?;
    let matrix = if args.matrix.is_empty() {
        remembered_matrix(config_now.as_deref())
    } else {
        args.matrix.clone()
    };
    Ok(AdoptArgs {
        main: Some(main),
        matrix,
        ..args.clone()
    })
}

fn adopt(w: &World, host: &dyn Host, args: &AdoptArgs) -> Result<Exit, Stop> {
    let cwd = w.fs.current_dir().map_err(internal)?;
    let repo = w.git.repo_root(&cwd).map_err(Stop::Usage)?;
    let resolved = resolve(w, host, &repo, args)?;
    let args = &resolved;
    let OnDisk {
        read: workflows,
        unread,
        gates,
    } = workflows_on_disk(w, &repo)?;
    let actions = |dir: &str| action_on_disk(w, &repo, dir);
    let mut plans = translate::plan(&workflows, &actions, &args.matrix);
    for p in plans.iter_mut().filter(|p| gates.contains(&p.workflow)) {
        p.role = Role::Keep(
            "vibecheck's own check: it checks vibecheck's evidence and runs no tests".into(),
        );
    }
    let mut notes = Vec::new();
    let (mut files, commands) = write_files(w, &repo, &plans, args, &mut notes)?;
    let trust = load_trust(w, &[])?;
    let (github, comparisons, skipped) = if args.github {
        side_by_side(
            w,
            host,
            &repo,
            args,
            &trust,
            (&workflows, &plans),
            &mut notes,
        )?
    } else {
        (Github::Off, Vec::new(), Vec::new())
    };
    files.extend(write_guidance(w, &repo, &plans, args)?);
    let mut seen = Vec::new();
    notes.retain(|n| {
        let fresh = !seen.contains(n);
        seen.push(n.clone());
        fresh
    });
    let gaps = config_gaps(&commands);
    let jobs = compare::verdicts(&plans, &gaps, &comparisons, &skipped, args.need);
    let (assumed, left_out) = assumptions(&plans);
    let mut a = Adoption {
        workflows: workflows.iter().map(|wf| wf.path.clone()).collect(),
        unread,
        jobs,
        assumptions: assumed,
        left_out,
        files,
        github,
        notes,
        next: Vec::new(),
    };
    a.next = next_steps(w, &repo, args, &a)?;
    if args.json {
        return Ok(Exit {
            code: EXIT_PASS,
            stdout: format!("{}\n", report::json(&a)),
        });
    }
    Ok(Exit {
        code: EXIT_PASS,
        stdout: screen(args.style, &report::text(&a)),
    })
}

/// The files adopt writes that git sees as new or changed, in a fixed order.
fn written_files(status: &[u8]) -> Vec<&'static str> {
    let changed: Vec<String> = status
        .split(|b| *b == 0)
        .filter_map(|e| e.get(3..))
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    [
        "vibecheck.toml",
        "claims.toml",
        "AGENTS.md",
        ".gitignore",
        GATE_FILE,
    ]
    .into_iter()
    .filter(|f| changed.iter().any(|c| c == f))
    .collect()
}

fn next_steps(w: &World, repo: &Path, args: &AdoptArgs, a: &Adoption) -> Result<Vec<String>, Stop> {
    use crate::compare::Verdict;
    let mut next = Vec::new();
    let status = w.git.status(repo, true).map_err(internal)?;
    let wrote = written_files(&status);
    // First make the checks real, then commit and run them.
    if a.workflows.is_empty() && a.unread.is_empty() {
        next.push("There is no CI to copy checks from: make the checks in vibecheck.toml this project's own test and lint commands (see its README, package.json, Makefile, mix.exs or pyproject.toml), with installs as [[setup]] steps.".into());
    }
    if !wrote.is_empty() {
        next.push(format!(
            "Review what vibecheck adopt wrote and commit it (git add {}), then check it with: vibecheck --nothing-to-show \"adds vibecheck\". Adding vibecheck changes no behavior, so it has no claim; the reason says so.",
            wrote.join(" ")
        ));
    }
    let gaps = a
        .jobs
        .iter()
        .any(|j| matches!(j.verdict, Verdict::NotMirrored(_)));
    if gaps {
        next.push("For each NOT MIRRORED step, add a [[check]] to vibecheck.toml that does the same, or leave that job in CI.".into());
    }
    let compared: usize = a.jobs.iter().map(|j| j.agree + j.disagree.len()).sum();
    match &a.github {
        Github::Unavailable(_) if a.workflows.is_empty() => {}
        Github::Unavailable(_) => next.push(
            "To compare with CI, install the GitHub CLI and run `gh auth login`, or pass --repo owner/name.".into(),
        ),
        Github::Read { .. } if a.jobs.iter().any(|j| j.verdict == Verdict::NotYet) => next.push(format!(
            "Run `vibecheck adopt --replay 5` to run vibecheck on {} of CI's commits (CI's failures first) and compare. A job needs a failure both caught before it is safe.",
            if compared > 0 { "more" } else { "5" }
        )),
        _ => {}
    }
    if a.jobs.iter().any(|j| j.verdict == Verdict::Disagrees) {
        next.push("Read each DISAGREES line: a job stays in CI until vibecheck and CI agree on every run compared.".into());
    }
    let safe: Vec<&str> = a
        .jobs
        .iter()
        .filter(|j| j.verdict == Verdict::Safe)
        .map(|j| j.job.as_str())
        .collect();
    if !safe.is_empty() {
        next.push(format!(
            "Switch off {}: delete it from its CI file and from the checks merges require (GitHub's branch protection or ruleset, or GitLab's \"pipelines must succeed\"), and require the \"vibecheck\" check instead{}.",
            safe.iter().map(|s| format!("\"{s}\"")).collect::<Vec<_>>().join(", "),
            if args.gate { "" } else { " (`vibecheck adopt --gate` writes that workflow)" }
        ));
        next.push(format!(
            "Merge queue: require \"vibecheck\" for the queue too. It passes only when the queued code is code vibecheck ran on, so a pull request must already be on top of {} when it enters the queue, and batches larger than one will fail.",
            args.main_branch()
        ));
    }
    next.push("Agents: AGENTS.md now says how to check a change and write a claim. Ask yours to add the first claim with its next change.".into());
    let claims = read_text(
        w,
        &repo.join("claims.toml"),
        vibecheck_core::limits::MAX_CLAIMS_BYTES,
    )?;
    if claims
        .is_none_or(|t| vibecheck_core::claims::parse(t.as_bytes()).is_ok_and(|c| c.is_empty()))
    {
        next.push("Until claims.toml has a claim that holds, `vibecheck gate` reads NOT READY, so merges cannot be gated on vibecheck yet: the first claim, with a test that fails on the old code, is what makes it ready.".into());
    }
    Ok(next)
}

/// The source a run's results came from.
fn source_for<'a>(srcs: &'a [Source], r: &CiRun) -> Option<&'a Source> {
    srcs.iter().find(|s| s.forge() == r.forge)
}

/// Where each CI's results can be read, and why not for each that can't:
/// GitHub for workflows on a github.com remote (or `--repo`), GitLab for
/// `.gitlab-ci.yml` on a GitLab remote, CircleCI for its config on a GitHub
/// or Bitbucket remote. GitLab and CircleCI are read without a token, so
/// only a public project's results can be.
fn sources(
    w: &World,
    repo: &Path,
    args: &AdoptArgs,
    workflows: &[Workflow],
) -> Result<(Vec<Source>, Vec<String>), Stop> {
    use crate::workflow::Provider;
    let remote = w.git.remote_url(repo).map_err(internal)?;
    let at = remote.as_deref().and_then(crate::ci_results::host_and_path);
    let mut srcs = Vec::new();
    let mut why_not = Vec::new();
    let has = |p: Provider| workflows.iter().any(|wf| wf.provider == p);
    if has(Provider::GitHub) || !has(Provider::GitLab) && !has(Provider::CircleCi) {
        match slug_for(w, repo, args)? {
            Some(slug) => srcs.push(Source::GitHub(slug)),
            None => why_not.push(
                "couldn't read GitHub Actions results: the remote isn't on github.com. To compare, pass --repo owner/name".into(),
            ),
        }
    }
    if has(Provider::GitLab) {
        match &at {
            Some((host, project)) if host != "github.com" && host != "bitbucket.org" => {
                srcs.push(Source::GitLab {
                    host: host.clone(),
                    project: project.clone(),
                });
            }
            _ => why_not
                .push("couldn't read GitLab CI results: the remote isn't a GitLab project".into()),
        }
    }
    if let Some(wf) = workflows
        .iter()
        .find(|wf| wf.provider == Provider::CircleCi)
    {
        let vcs = match at.as_ref().map(|(h, _)| h.as_str()) {
            Some("github.com") => Some("github"),
            Some("bitbucket.org") => Some("bitbucket"),
            _ => None,
        };
        match (vcs, &at) {
            (Some(vcs), Some((_, slug))) if slug.matches('/').count() == 1 => {
                srcs.push(Source::CircleCi {
                    vcs: vcs.into(),
                    slug: slug.clone(),
                    file: wf.path.clone(),
                });
            }
            _ => why_not.push(
                "couldn't read CircleCI results: the remote isn't on github.com or bitbucket.org"
                    .into(),
            ),
        }
    }
    Ok((srcs, why_not))
}

/// The vibecheck run of `commit`'s code: a replay, or a run on the commit.
fn vibecheck_run(
    w: &World,
    host: &dyn Host,
    cx: &Context,
    trust: &Trust,
    commit: &str,
) -> Result<Option<VcRun>, String> {
    if let Some(r) = replay_run(w, host, &cx.repo, trust, commit)? {
        return Ok(Some(r));
    }
    let f = evidence::gather(w, cx, commit, Reach::Local).map_err(|s| s.message().to_string())?;
    if let Some(p) = f.cant_tell.first() {
        return Err(format!(
            "evidence for this code fails its own checks ({}: {})",
            p.source, p.why
        ));
    }
    Ok(f.latest().map(|r| VcRun {
        source: r.source.clone(),
        replay: false,
        steps: steps_of(&r.bundle, |p| evidence::read_log(w, cx, &r.loc, p)),
        tools: tools_of(&r.bundle),
    }))
}

/// The toolchain versions the run's signed bundle recorded.
fn tools_of(b: &Attestation) -> Vec<(String, String)> {
    b.environment
        .tools
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The run's steps, each failed one with the line of its log, read by
/// `log`, that says a command was not found.
fn steps_of(b: &Attestation, log: impl Fn(&str) -> Result<Vec<u8>, String>) -> Vec<VcStep> {
    let step = |setup: bool| {
        let log = &log;
        move |s: &vibecheck_core::bundle::StepRecord| {
            // A log that can't be read here was checked with its bundle;
            // reading it again failing says nothing about a missing tool.
            let failed_log = if succeeded(s) {
                None
            } else {
                log(&s.log_path).ok()
            };
            VcStep {
                command: s.command.clone(),
                kind: s.kind.clone(),
                ok: succeeded(s),
                setup,
                exit_code: s.exit_code,
                missing: failed_log.as_deref().and_then(compare::missing_command),
                names_config: failed_log.as_deref().and_then(compare::names_config),
                schema_drift: failed_log.as_deref().and_then(compare::schema_drift),
            }
        }
    };
    b.setup
        .iter()
        .map(step(true))
        .chain(b.checks.iter().map(step(false)))
        .collect()
}

fn replay_dir(repo: &Path, commit: &str) -> PathBuf {
    repo.join(REPLAY_DIR).join(commit)
}

/// A replay's bundle, checked like `validate` does, against CI's commit
/// plus the vibecheck.toml kept beside it, recreated here.
fn replay_run(
    w: &World,
    host: &dyn Host,
    repo: &Path,
    trust: &Trust,
    commit: &str,
) -> Result<Option<VcRun>, String> {
    let dir = replay_dir(repo, commit);
    let file = dir.join(BUNDLE_FILE);
    if !w.fs.exists(&file)? {
        return Ok(None);
    }
    let rel = format!("{REPLAY_DIR}/{}", &commit[..12]);
    let bad = |e: String| format!("the replay in {rel} does not check out: {e}");
    let bundle = check_bundle(&w.fs.read(&file, MAX_BUNDLE_BYTES)?, trust).map_err(bad)?;
    for s in bundle.all_steps() {
        let log =
            w.fs.read(&dir.join(&s.log_path), MAX_LOG_READ_BYTES)
                .map_err(bad)?;
        if sha256_hex(&log) != s.log_sha256 {
            return Err(bad(format!("log {} does not match its hash", s.log_path)));
        }
    }
    let config =
        w.fs.read(&dir.join("vibecheck.toml"), MAX_CONFIG_BYTES)
            .map_err(bad)?;
    let replayed = host
        .commit_with_file(repo, commit, "vibecheck.toml", &config)
        .map_err(bad)?;
    if w.git.tree_of(repo, &replayed)? != bundle.subject.tree_hash {
        return Err(bad(
            "it ran on other code than CI's commit plus its vibecheck.toml".into(),
        ));
    }
    let mut steps = steps_of(&bundle, |p| w.fs.read(&dir.join(p), MAX_LOG_READ_BYTES));
    // When CI's commit had a vibecheck.toml too, CI's run had it to fail on.
    if w.git
        .read_file_at(repo, commit, "vibecheck.toml", MAX_CONFIG_BYTES)?
        .is_some()
    {
        steps.iter_mut().for_each(|s| s.names_config = None);
    }
    Ok(Some(VcRun {
        source: rel,
        replay: true,
        steps,
        tools: tools_of(&bundle),
    }))
}

fn plans_at(
    w: &World,
    repo: &Path,
    commit: &str,
    wf_path: &str,
    prefer: &[(String, String)],
) -> Vec<JobPlan> {
    use crate::other_ci::{read_circleci, read_gitlab, CIRCLECI_FILES, GITLAB_FILE};
    let Ok(Some(bytes)) = w
        .git
        .read_file_at(repo, commit, wf_path, MAX_WORKFLOW_BYTES)
    else {
        return Vec::new();
    };
    let Some(wf) = String::from_utf8(bytes).ok().and_then(|t| {
        if wf_path == GITLAB_FILE {
            let file = |p: &str| {
                w.git
                    .read_file_at(repo, commit, p, MAX_WORKFLOW_BYTES)
                    .ok()
                    .flatten()
                    .and_then(|b| String::from_utf8(b).ok())
            };
            read_gitlab(&t, &file).ok()
        } else if CIRCLECI_FILES.contains(&wf_path) {
            read_circleci(wf_path, &t).ok()
        } else {
            workflow::read(wf_path, &t).ok()
        }
    }) else {
        return Vec::new();
    };
    let actions = |dir: &str| action_at(w, repo, commit, dir);
    translate::plan(&[wf], &actions, prefer)
}

fn slug_for(w: &World, repo: &Path, args: &AdoptArgs) -> Result<Option<String>, Stop> {
    if let Some(s) = &args.repo {
        return Ok(Some(s.clone()));
    }
    let remote = w.git.remote_url(repo).map_err(internal)?;
    Ok(remote.as_deref().and_then(github::slug))
}

fn is_here(w: &World, repo: &Path, commit: &str) -> bool {
    w.git.resolve_commit(repo, commit).ok().flatten().as_deref() == Some(commit)
}

/// What both sides found, and how many runs had no vibecheck run.
struct Found {
    comparisons: Vec<Comparison>,
    skipped: Vec<Skipped>,
    compared: usize,
    none: usize,
}

/// Every other finished run of each commit vibecheck ran, so an older
/// commit replayed for its failure is compared in every workflow.
fn add_sibling_runs(
    w: &World,
    host: &dyn Host,
    srcs: &[Source],
    cx: &Context,
    runs: &mut Vec<CiRun>,
) {
    let mut commits: Vec<String> = Vec::new();
    for r in runs.iter() {
        if !commits.contains(&r.head_sha)
            && matches!(
                vibecheck_run(w, host, cx, &cx.trust, &r.head_sha),
                Ok(Some(_))
            )
        {
            commits.push(r.head_sha.clone());
        }
    }
    for c in commits.iter().take(MAX_COMPARED_RUNS) {
        for src in srcs {
            let Ok(more) = src.runs_of(host, c) else {
                continue;
            };
            for r in more {
                let known = runs.iter().any(|o| crate::ci_results::same_run(o, &r));
                if !known && r.conclusion.is_some() && r.head_sha == *c {
                    runs.push(r);
                }
            }
        }
    }
}

/// Compares each CI run on code vibecheck also ran.
fn compare_runs(
    w: &World,
    host: &dyn Host,
    srcs: &[Source],
    args: &AdoptArgs,
    cx: &Context,
    runs: &[&CiRun],
    notes: &mut Vec<String>,
) -> Found {
    let mut f = Found {
        comparisons: Vec::new(),
        skipped: Vec::new(),
        compared: 0,
        none: 0,
    };
    for r in runs {
        let vc = match vibecheck_run(w, host, cx, &cx.trust, &r.head_sha) {
            Ok(Some(v)) => v,
            Ok(None) => {
                f.none += 1;
                continue;
            }
            Err(e) => {
                notes.push(format!("{}: {e}", &r.head_sha[..7]));
                continue;
            }
        };
        if f.compared == MAX_COMPARED_RUNS {
            notes.push(format!("compared only the newest {MAX_COMPARED_RUNS} runs"));
            break;
        }
        let Some(src) = source_for(srcs, r) else {
            continue;
        };
        let mut jobs: Vec<CiJob> = match src.jobs(host, r) {
            Ok(j) => j,
            Err(e) => {
                notes.push(format!("CI run {}: {e}", r.url));
                continue;
            }
        };
        let plans = plans_at(w, &cx.repo, &r.head_sha, &r.workflow_path, &args.matrix);
        // Only a job that failed at a step running a check beside setup
        // needs its log, to tell which part failed.
        for j in &mut jobs {
            if plans
                .iter()
                .any(|p| p.ci_name == j.name && compare::needs_ci_log(j, p))
            {
                j.failed_lines = src.failed_lines(host, j);
            }
        }
        let (c, s) = compare::compare(&compare::Sample {
            run: r,
            jobs: &jobs,
            plans: &plans,
            vc: &vc,
        });
        f.comparisons.extend(c);
        f.skipped.extend(s);
        f.compared += 1;
    }
    f
}

/// Each CI's finished runs of the commits `--replay-commit` names, which
/// may be older than the runs read.
/// The commits with a replay committed under `REPLAY_DIR`.
fn replayed_commits(w: &World, repo: &Path) -> Vec<String> {
    let dir = repo.join(REPLAY_DIR);
    if !w.fs.exists(&dir).unwrap_or(false) {
        return Vec::new();
    }
    let mut out: Vec<String> =
        w.fs.list_dir(&dir, crate::limits::MAX_REPLAYED_DIRS)
            .unwrap_or_default()
            .into_iter()
            .filter(|c| vibecheck_core::digest::is_git_oid(c))
            .collect();
    out.sort();
    out
}

fn add_asked_runs(
    host: &dyn Host,
    srcs: &[Source],
    commits: &[String],
    runs: &mut Vec<CiRun>,
    notes: &mut Vec<String>,
) {
    for c in commits {
        let mut found = false;
        for src in srcs {
            for r in src.runs_of(host, c).unwrap_or_default() {
                found |= r.conclusion.is_some();
                if !runs.iter().any(|o| crate::ci_results::same_run(o, &r)) {
                    runs.push(r);
                }
            }
        }
        if !found {
            notes.push(format!(
                "--replay-commit {}: no finished CI run of it found{}",
                &c[..12],
                if srcs.iter().any(|s| s.forge() == Forge::CircleCi) {
                    " (CircleCI can't be asked by commit, only its recent runs are read)"
                } else {
                    ""
                }
            ));
        }
    }
}

/// The `--replay-commit` ids in full: a short one is looked up in this
/// clone, and one that names no single commit here is left out, saying so.
fn full_commits(w: &World, repo: &Path, asked: &[String], notes: &mut Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for c in asked {
        if c.len() == 40 {
            out.push(c.clone());
            continue;
        }
        match w.git.resolve_commit(repo, &format!("{c}^{{commit}}")) {
            Ok(Some(full)) => out.push(full),
            _ => notes.push(format!(
                "--replay-commit {c}: no single commit in this clone starts with it; give its full 40-character id"
            )),
        }
    }
    out
}

/// Each CI's recent finished runs, with a note for each CI that could not
/// be read; `None`, with the reasons as the last note, when none could.
fn recent_runs(
    host: &dyn Host,
    srcs: &[Source],
    n: usize,
    notes: &mut Vec<String>,
) -> Option<Vec<CiRun>> {
    let mut runs = Vec::new();
    let mut errors = Vec::new();
    for src in srcs {
        match src.recent(host, n) {
            Ok(r) => runs.extend(r),
            Err(e) => errors.push(format!("{}: {e}", src.label())),
        }
    }
    if errors.len() == srcs.len() {
        notes.push(errors.join("; "));
        return None;
    }
    notes.extend(errors);
    Some(runs)
}

/// The merge-check jobs vibecheck mirrors whole, whose runs it can compare.
fn comparable(plans: &[JobPlan]) -> Vec<&JobPlan> {
    plans
        .iter()
        .filter(|p| p.role == Role::MergeCheck && p.gaps().is_empty())
        .collect()
}

fn side_by_side(
    w: &World,
    host: &dyn Host,
    repo: &Path,
    args: &AdoptArgs,
    trust: &Trust,
    (workflows, plans): (&[Workflow], &[JobPlan]),
    notes: &mut Vec<String>,
) -> Result<(Github, Vec<Comparison>, Vec<Skipped>), Stop> {
    let args = &AdoptArgs {
        commits: full_commits(w, repo, &args.commits, notes),
        ..args.clone()
    };
    let (srcs, why_not) = sources(w, repo, args, workflows)?;
    if srcs.is_empty() {
        let why = why_not.join("; ");
        return Ok((Github::Unavailable(why), Vec::new(), Vec::new()));
    }
    notes.extend(why_not);
    let Some(mut runs) = recent_runs(host, &srcs, args.runs, notes) else {
        let why = notes.pop().unwrap_or_default();
        return Ok((Github::Unavailable(why), Vec::new(), Vec::new()));
    };
    add_asked_runs(host, &srcs, &args.commits, &mut runs, notes);
    // CI's runs of every commit replayed before, so a failure replayed
    // from outside the runs read still counts on later runs of adopt.
    let replayed = replayed_commits(w, repo)
        .into_iter()
        .filter(|c| !args.commits.contains(c) && !runs.iter().any(|r| r.head_sha == *c))
        .take(MAX_COMPARED_RUNS)
        .collect::<Vec<_>>();
    add_asked_runs(host, &srcs, &replayed, &mut runs, &mut Vec::new());
    let done: Vec<&CiRun> = runs.iter().filter(|r| r.conclusion.is_some()).collect();
    let cx = evidence::context(w, repo, trust.clone());
    let (replayed, replay_problems) = if args.replay > 0 || !args.commits.is_empty() {
        replay(
            w,
            host,
            &cx,
            (&srcs, &comparable(plans)),
            args,
            &done,
            notes,
        )?
    } else {
        (0, Vec::new())
    };
    let mut local: Vec<CiRun> = done
        .iter()
        .filter(|r| is_here(w, repo, &r.head_sha))
        .map(|r| (*r).clone())
        .collect();
    let elsewhere = done.len() - local.len();
    if elsewhere > 0 {
        notes.push(format!(
            "{elsewhere} runs are on commits this clone doesn't have, such as deleted branches; --replay fetches the ones it runs"
        ));
    }
    add_sibling_runs(w, host, &srcs, &cx, &mut local);
    let local: Vec<&CiRun> = local.iter().collect();
    let f = compare_runs(w, host, &srcs, args, &cx, &local, notes);
    let gh = Github::Read {
        repo: srcs
            .iter()
            .map(Source::label)
            .collect::<Vec<_>>()
            .join(" and "),
        runs: runs.len().max(local.len()),
        compared: f.compared,
        replayed,
        no_vibecheck_run: f.none,
        replay_problems,
    };
    Ok((gh, f.comparisons, f.skipped))
}

/// vibecheck.toml as committed at HEAD, when nothing else is uncommitted.
fn committed_config(w: &World, repo: &Path) -> Result<Option<Vec<u8>>, Stop> {
    let head = w
        .git
        .resolve_commit(repo, "HEAD")
        .map_err(internal)?
        .ok_or_else(|| Stop::Usage("no HEAD commit".into()))?;
    let committed = w
        .git
        .read_file_at(
            repo,
            &head,
            vibecheck_core::config::CONFIG_FILE,
            MAX_CONFIG_BYTES,
        )
        .map_err(internal)?;
    let dirty = !w.git.status(repo, true).map_err(internal)?.is_empty();
    Ok(committed.filter(|_| !dirty))
}

/// CI's commits with no vibecheck run yet, fetched when this clone lacks
/// them: the commits asked for first, then failures at a check vibecheck
/// runs, then passes. A failure on CI's own machine, before any check
/// ran, can never be a failure both caught, so it is replayed only when
/// asked for.
fn pick_replays<'a>(
    w: &World,
    host: &dyn Host,
    cx: &Context,
    srcs: &[Source],
    comparable: &[&JobPlan],
    (n, commits, again, config): (usize, &[String], bool, &[u8]),
    runs: &[&'a CiRun],
) -> (Vec<&'a CiRun>, Vec<String>) {
    let mut problems = Vec::new();
    let mut order: Vec<&CiRun> = runs.to_vec();
    order.sort_by_key(|r| {
        (
            !commits.contains(&r.head_sha),
            r.conclusion.as_deref() != Some("failure"),
        )
    });
    let want = n
        .saturating_add(commits.len())
        .min(crate::limits::MAX_REPLAYS);
    // Each candidate costs one API call; look at a bounded number.
    let mut ranked: Vec<(u8, &CiRun)> = Vec::new();
    for r in order.into_iter().take(want.saturating_mul(4)) {
        if ranked.iter().any(|(_, p)| p.head_sha == r.head_sha) {
            continue;
        }
        let asked = commits.contains(&r.head_sha);
        match replay_rank(host, srcs, comparable, r) {
            Some(_) if asked => ranked.push((0, r)),
            Some(rank) if rank < 3 => ranked.push((rank, r)),
            _ => {}
        }
    }
    ranked.sort_by_key(|(rank, _)| *rank);
    let mut picked: Vec<&CiRun> = Vec::new();
    for (_, r) in ranked {
        if picked.len() == want {
            break;
        }
        if !is_here(w, &cx.repo, &r.head_sha) {
            if let Err(e) = host.fetch_commit(&cx.repo, &r.head_sha) {
                problems.push(format!(
                    "CI's commit {} is not in this clone, and fetching it from origin failed, so it was not replayed. Check where origin points (`git remote get-url origin`, which applies any url.<base>.insteadOf). git said: {e}",
                    &r.head_sha[..12]
                ));
                continue;
            }
        }
        if matches!(
            vibecheck_run(w, host, cx, &cx.trust, &r.head_sha),
            Ok(Some(_))
        ) && !stale_replay(w, &cx.repo, &r.head_sha, config)
            && !(again && commits.contains(&r.head_sha))
        {
            continue;
        }
        picked.push(r);
    }
    (picked, problems)
}

/// The commit's replay ran another vibecheck.toml than `config`, so it
/// says nothing about the checks as they are now: it is replayed again.
fn stale_replay(w: &World, repo: &Path, commit: &str, config: &[u8]) -> bool {
    let kept = replay_dir(repo, commit).join("vibecheck.toml");
    w.fs.read(&kept, MAX_CONFIG_BYTES)
        .is_ok_and(|old| old != config)
}

/// What a replay of the run can show, best first: 1 when a job vibecheck
/// can compare failed at a step vibecheck checks, 2 when one passed, 3
/// when they only failed on CI's own machine; `None` when none passed or
/// failed (cancelled or skipped jobs have nothing to compare, even when
/// GitHub calls the run a failure).
fn replay_rank(host: &dyn Host, srcs: &[Source], comparable: &[&JobPlan], r: &CiRun) -> Option<u8> {
    let jobs = source_for(srcs, r).and_then(|src| src.jobs(host, r).ok())?;
    jobs.iter()
        .filter_map(|j| {
            let plan = comparable.iter().find(|p| p.ci_name == j.name)?;
            match j.conclusion.as_deref() {
                Some("failure") if crate::compare::failed_at_a_check(j, plan) => Some(1),
                Some("success") => Some(2),
                Some("failure") => Some(3),
                _ => None,
            }
        })
        .min()
}

/// Runs vibecheck on one CI commit plus `config`; the directory to
/// commit, or why not.
fn replay_one(
    w: &World,
    host: &dyn Host,
    cx: &Context,
    args: &AdoptArgs,
    commit: &str,
    config: &[u8],
) -> Result<PathBuf, String> {
    let short = &commit[..7];
    let replayed = host.commit_with_file(
        &cx.repo,
        commit,
        vibecheck_core::config::CONFIG_FILE,
        config,
    )?;
    let dir = replay_dir(&cx.repo, commit);
    // A replay with an earlier vibecheck.toml is replaced; git history
    // keeps it.
    let again = w.fs.exists(&dir)?;
    if again {
        w.fs.remove_dir_all(&dir)?;
    }
    w.proc.stderr_line(&format!(
        "vibecheck adopt: replaying CI's commit {}{} with this vibecheck.toml",
        &commit[..12],
        if again { " again" } else { "" }
    ));
    let exit = verify::run(
        w,
        &VerifyArgs {
            base: commit.to_string(),
            head: replayed,
            out: Some(dir.clone()),
            session: None,
            keep_worktree: false,
            allow_dirty: false,
            nothing_to_show: Some(
                "vibecheck adopt replays CI's commit with this vibecheck.toml".into(),
            ),
            style: Style::Plain,
            platform: args.platform.clone(),
            version: args.version.clone(),
            jj: false,
        },
    );
    if exit.code > 1 {
        return Err(format!(
            "replay of {short} stopped (exit {}); see the lines above",
            exit.code
        ));
    }
    w.fs.write_atomic(&dir.join("vibecheck.toml"), config, false)?;
    let bundle = check_bundle(
        &w.fs.read(&dir.join(BUNDLE_FILE), MAX_BUNDLE_BYTES)?,
        &cx.trust,
    )
    .map_err(|e| format!("replay of {short}: {e}"))?;
    let leaked = vibecheck_core::flow::results::leaked_variables(w, &bundle, &dir)
        .map_err(|s| s.message().to_string())?;
    if !leaked.is_empty() {
        return Err(format!(
            "replay of {short} not committed: its logs contain the value of {}",
            leaked.join(", ")
        ));
    }
    Ok(dir)
}

/// How replays reach a database of their own, from what vibecheck.toml
/// passes the checks; when the checks seem to use PostgreSQL but say
/// nothing of where, a note says what to do instead.
fn replay_database(w: &World, config: &[u8], notes: &mut Vec<String>) -> Option<replay_db::Reach> {
    let parsed = vibecheck_core::config::parse(config).ok()?;
    let reach = replay_db::reach(&parsed.env_pass, &|n| w.proc.env_var(n));
    if reach.is_some() {
        return reach;
    }
    if replay_db::uses_postgres(&[&String::from_utf8_lossy(config)]) {
        notes.push("replays shared this machine's test database, so one replay's tables meet the next: vibecheck.toml passes the checks no PGPORT, PGHOST or postgres:// URL to point at a database of each replay's own. Add PGPORT (and PGHOST) to [env] pass and have the test config read them; until then, reset the database before each replay and redo it with --replay-commit <sha> --replay-again".into());
    }
    None
}

/// Runs vibecheck on up to `args.replay` of CI's commits that have no
/// vibecheck run yet, failures first, each as CI's code plus this
/// checkout's committed vibecheck.toml, and commits the results.
fn replay(
    w: &World,
    host: &dyn Host,
    cx: &Context,
    (srcs, comparable): (&[Source], &[&JobPlan]),
    args: &AdoptArgs,
    runs: &[&CiRun],
    notes: &mut Vec<String>,
) -> Result<(usize, Vec<String>), Stop> {
    let Some(config) = committed_config(w, &cx.repo)? else {
        notes.push(
            "not replayed: --replay needs vibecheck.toml committed and nothing else uncommitted"
                .into(),
        );
        return Ok((0, Vec::new()));
    };
    let mut dirs = Vec::new();
    let (picked, mut problems) = pick_replays(
        w,
        host,
        cx,
        srcs,
        comparable,
        (args.replay, &args.commits, args.again, &config),
        runs,
    );
    let db = replay_database(w, &config, notes);
    for r in picked {
        // Each replay gets an empty PostgreSQL of its own, when the checks
        // say where to find one; it is gone once the replay ends.
        let server = db.as_ref().and_then(|reach| {
            let users = reach.users(w.proc.env_var("USER"));
            match host.start_postgres(&users) {
                Ok((port, dir)) => Some((reach.env(port), dir)),
                Err(e) => {
                    notes.push(format!(
                        "replay of {} shared this machine's database: starting one of its own failed ({e}). Reset the database and redo it with --replay-commit {} --replay-again",
                        &r.head_sha[..7],
                        &r.head_sha[..7]
                    ));
                    None
                }
            }
        });
        let result = match &server {
            Some((env, _)) => {
                let proc = replay_db::WithEnv {
                    inner: w.proc,
                    env: env.clone(),
                };
                let own = World { proc: &proc, ..*w };
                replay_one(&own, host, cx, args, &r.head_sha, &config)
            }
            None => replay_one(w, host, cx, args, &r.head_sha, &config),
        };
        if let Some((_, dir)) = &server {
            host.stop_postgres(dir);
        }
        match result {
            Ok(d) => dirs.push(d),
            Err(e) => problems.push(e),
        }
    }
    let n = dirs.len();
    if n > 0 {
        let msg = format!("vibecheck adopt: replayed {n} of CI's commits");
        if let Err(e) = w.git.commit_proof(&cx.repo, &dirs, &msg) {
            problems.push(format!(
                "replays kept in {REPLAY_DIR}/ but not committed: {e}"
            ));
        }
    }
    Ok((n, problems))
}
