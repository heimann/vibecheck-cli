//! One comparison: two clean copies, the same inputs, every run recorded.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Map, Value};

use crate::claims::{self, Declared};
use crate::config::{self, Category, Config, Mode, Rule, SourceKind, Stdout};
use crate::inputs::{self, Gathered, Input};
use crate::json;
use crate::limits;
use crate::run::{self, Copy, Ended, Request};

pub struct Args {
    pub repo: PathBuf,
    pub base: String,
    pub head: String,
    pub out: Option<PathBuf>,
    pub keep: bool,
    pub session: Option<String>,
    /// A behavior.toml outside the code, for repos this tool must not write
    /// to. Its harness files are read beside it and copied into both copies.
    pub config: Option<PathBuf>,
    /// A claims.toml outside the code, standing in for the new code's. Its
    /// claims cannot match the repo, so no evidence records are written.
    pub claims: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Old,
    New,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Old => "old",
            Side::New => "new",
        }
    }
}

/// What the comparison knows before anything runs.
pub struct Plan {
    pub repo: PathBuf,
    pub base: String,
    pub head: String,
    pub tree: String,
    pub config: Config,
    pub rules: Vec<Rule>,
    pub categories: Vec<Category>,
    pub config_changed: bool,
    /// Where harness files come from when the config is outside the code.
    pub outside_config: Option<PathBuf>,
    pub outside_claims: bool,
    pub declared: Vec<Declared>,
    pub retired: Vec<String>,
    pub has_claims: bool,
    pub work: PathBuf,
    pub out: PathBuf,
    pub keep: bool,
    pub session: Option<String>,
}

/// Every run of one version: `runs[repeat][input]`.
pub type Runs = Vec<Vec<Result<Value, String>>>;

pub fn plan(args: Args) -> Result<Plan, String> {
    let repo = PathBuf::from(run::git(&args.repo, &["rev-parse", "--show-toplevel"])?.trim());
    let base = run::resolve(&repo, &args.base)?;
    let head = run::resolve(&repo, &args.head)?;
    let tree = run::attested_tree(&repo, &head)?;
    let text = |commit: &str, path: &str| -> Result<Option<String>, String> {
        run::file_at(&repo, commit, path)?
            .map(|b| String::from_utf8(b).map_err(|_| format!("{path} at {commit} is not UTF-8")))
            .transpose()
    };
    let read_outside = |p: &Path| -> Result<String, String> {
        let bytes = run::read_bounded(p, limits::MAX_FILE_BYTES)?;
        String::from_utf8(bytes).map_err(|_| format!("{} is not UTF-8", p.display()))
    };
    let config_text = match &args.config {
        Some(p) => read_outside(p)?,
        None => text(&head, "behavior.toml")?
            .ok_or_else(|| format!("the new code ({}) has no behavior.toml", short(&head)))?,
    };
    let config = config::parse(&config_text)?;
    let rules = config::rules(&config)?;
    let categories = config::categories(&config)?;
    let config_changed = args.config.is_none()
        && text(&base, "behavior.toml")?.as_deref() != Some(config_text.as_str());
    let outside_config = args.config.as_deref().map(dir_of).transpose()?;
    let base_claims = text(&base, "claims.toml")?
        .map(|t| claims::parse(&t))
        .transpose()?;
    let new_claims = match &args.claims {
        Some(p) => Some(claims::parse(&read_outside(p)?)?),
        None => text(&head, "claims.toml")?
            .map(|t| claims::parse(&t))
            .transpose()?,
    };
    let has_claims = new_claims.is_some();
    let (b, n) = (
        base_claims.unwrap_or_default(),
        new_claims.unwrap_or_default(),
    );
    let declared = claims::declared(&b, &n)?;
    let retired = claims::retired(&b, &n);
    let tag = format!("{}-{}", short(&base), short(&head));
    let work =
        std::env::temp_dir().join(format!("vibecheck-behavior-{tag}-{}", std::process::id()));
    let out = args
        .out
        .unwrap_or_else(|| std::env::temp_dir().join("vibecheck-behavior").join(&tag));
    Ok(Plan {
        repo,
        base,
        head,
        tree,
        config,
        rules,
        categories,
        config_changed,
        outside_config,
        outside_claims: args.claims.is_some(),
        declared,
        retired,
        has_claims,
        work,
        out,
        keep: args.keep,
        session: args.session,
    })
}

fn dir_of(path: &Path) -> Result<PathBuf, String> {
    let full = fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(full.parent().map(Path::to_path_buf).unwrap_or_default())
}

pub fn short(commit: &str) -> &str {
    commit.get(..12).unwrap_or(commit)
}

/// The clean copies, set up and ready, with the inputs gathered.
pub struct Ready {
    pub old: Copy,
    pub new: Copy,
    pub gathered: Gathered,
}

pub fn prepare(plan: &Plan, say: &dyn Fn(&str)) -> Result<Ready, String> {
    if plan.out.exists() {
        fs::remove_dir_all(&plan.out).map_err(|e| format!("{}: {e}", plan.out.display()))?;
    }
    for dir in [
        plan.work.join("inputs"),
        plan.work.join("runs"),
        plan.out.join("logs"),
    ] {
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    say(&format!(
        "making clean copies of {} (old) and {} (new)",
        short(&plan.base),
        short(&plan.head)
    ));
    let mut old = Copy::add(&plan.repo, &plan.work.join("old"), &plan.base)?;
    let mut new = Copy::add(&plan.repo, &plan.work.join("new"), &plan.head)?;
    old.keep = plan.keep;
    new.keep = plan.keep;
    for file in &plan.config.harness.files {
        match &plan.outside_config {
            Some(dir) => {
                for copy in [&old, &new] {
                    if copy.path.join(file).exists() {
                        return Err(format!(
                            "harness file `{file}` would overwrite a file in the code"
                        ));
                    }
                    let bytes = run::read_bounded(&dir.join(file), limits::MAX_FILE_BYTES)?;
                    run::write_atomic(&copy.path.join(file), &bytes)?;
                    copy_mode(&dir.join(file), &copy.path.join(file))?;
                }
            }
            None => {
                let bytes = run::file_at(&plan.repo, &plan.head, file)?
                    .ok_or_else(|| format!("harness file `{file}` is not in the new code"))?;
                run::write_atomic(&old.path.join(file), &bytes)?;
                copy_mode(&new.path.join(file), &old.path.join(file))?;
            }
        }
    }
    for (side, copy) in [(Side::Old, &mut old), (Side::New, &mut new)] {
        adopt_caches(plan, side, copy)?;
        setup(plan, side, &copy.path, say)?;
    }
    say("gathering inputs");
    let gathered = gather(plan, &new.path)?;
    for input in &gathered.inputs {
        run::write_atomic(&input_file(plan, input), input.canonical.as_bytes())?;
    }
    Ok(Ready { old, new, gathered })
}

fn copy_mode(from: &Path, to: &Path) -> Result<(), String> {
    let perms = fs::metadata(from)
        .map_err(|e| format!("{}: {e}", from.display()))?
        .permissions();
    fs::set_permissions(to, perms).map_err(|e| format!("{}: {e}", to.display()))
}

fn input_file(plan: &Plan, input: &Input) -> PathBuf {
    plan.work
        .join("inputs")
        .join(format!("{}.json", input.sha256))
}

/// Each version gets its own cache directories, kept between comparisons
/// beside the copies (same filesystem, so they can be moved in and out), so
/// build output never leaks from one version to the other.
fn adopt_caches(plan: &Plan, side: Side, copy: &mut Copy) -> Result<(), String> {
    for dir in &plan.config.env.cache_dirs {
        let repo_tag = json::sha256_hex(plan.repo.to_string_lossy().as_bytes());
        let home = std::env::temp_dir()
            .join("vibecheck-behavior-cache")
            .join(&repo_tag[..16])
            .join(side.name())
            .join(dir);
        copy.adopt_cache(&home, dir)?;
    }
    Ok(())
}

pub fn env(plan: &Plan, scratch: &Path, extra: &[(&str, String)]) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for name in &plan.config.env.pass {
        if let Ok(value) = std::env::var(name) {
            env.insert(name.clone(), value);
        }
    }
    env.entry("HOME".into())
        .or_insert_with(|| scratch.to_string_lossy().into_owned());
    for (k, v) in &plan.config.env.set {
        env.insert(k.clone(), v.clone());
    }
    env.insert(
        "VIBECHECK_BEHAVIOR_SCRATCH".into(),
        scratch.to_string_lossy().into_owned(),
    );
    for (k, v) in extra {
        env.insert((*k).to_string(), v.clone());
    }
    env
}

fn fresh_dir(path: &Path) -> Result<(), String> {
    if path.exists() {
        fs::remove_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    fs::create_dir_all(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn setup(plan: &Plan, side: Side, copy: &Path, say: &dyn Fn(&str)) -> Result<(), String> {
    for (i, step) in plan.config.setup.iter().enumerate() {
        say(&format!(
            "setup {} in the {} copy: {}",
            i + 1,
            side.name(),
            step.run
        ));
        let scratch = plan.work.join(format!("setup-{}-{i}", side.name()));
        fresh_dir(&scratch)?;
        let log = plan
            .out
            .join("logs")
            .join(format!("{}-setup-{}", side.name(), i + 1));
        let (stdout, stderr) = (log.with_extension("out"), log.with_extension("err"));
        let env = env(plan, &scratch, &[]);
        let ended = run::run(&Request {
            command: &step.run,
            cwd: copy,
            env: &env,
            stdin: None,
            stdout: &stdout,
            stderr: &stderr,
            timeout: Duration::from_secs(step.timeout_secs),
        })?;
        if ended != Ended::Exit(0) {
            return Err(format!(
                "setup step `{}` in the {} copy ended with {ended:?}; nothing was compared (logs: {})",
                step.run,
                side.name(),
                stderr.display()
            ));
        }
    }
    Ok(())
}

fn gather(plan: &Plan, new: &Path) -> Result<Gathered, String> {
    let mut gathered = Gathered::default();
    let mut seen = BTreeSet::new();
    for source in &plan.config.inputs {
        match source.kind {
            SourceKind::File => {
                // Beside an outside config, else in the new code.
                let root = plan.outside_config.as_deref().unwrap_or(new);
                let path = root.join(source.path.as_deref().unwrap_or_default());
                let bytes = run::read_bounded(&path, limits::MAX_FILE_BYTES)?;
                let text = String::from_utf8(bytes)
                    .map_err(|_| format!("{} is not UTF-8", path.display()))?;
                gathered.add_lines(&source.name, &text, &mut seen)?;
            }
            SourceKind::Command | SourceKind::Record => {
                let text = source_command(plan, new, source)?;
                gathered.add_lines(&source.name, &text, &mut seen)?;
            }
            SourceKind::Generate => {
                let template = source
                    .template
                    .as_ref()
                    .ok_or("generate needs a template")?;
                let made = inputs::generate(
                    template,
                    source.count.unwrap_or(0),
                    source.seed.unwrap_or(0),
                )?;
                let mut added = 0usize;
                for value in made {
                    added += usize::from(gathered.add(&source.name, value, &mut seen)?);
                }
                gathered.per_source.push((source.name.clone(), added));
            }
        }
    }
    if gathered.inputs.is_empty() {
        return Err("the input sources gave no inputs; nothing would be compared".into());
    }
    Ok(gathered)
}

/// Runs a `command` or `record` source in the new copy and returns its lines.
fn source_command(plan: &Plan, new: &Path, source: &config::Source) -> Result<String, String> {
    let scratch = plan.work.join(format!("source-{}", source.name));
    fresh_dir(&scratch)?;
    let record = scratch.join("recorded.jsonl");
    let log = plan
        .out
        .join("logs")
        .join(format!("source-{}", source.name));
    let (stdout, stderr) = (log.with_extension("out"), log.with_extension("err"));
    let env = env(
        plan,
        &scratch,
        &[(
            "VIBECHECK_BEHAVIOR_RECORD",
            record.to_string_lossy().into_owned(),
        )],
    );
    let run_cmd = source.run.as_deref().unwrap_or_default();
    let ended = run::run(&Request {
        command: run_cmd,
        cwd: new,
        env: &env,
        stdin: None,
        stdout: &stdout,
        stderr: &stderr,
        timeout: Duration::from_secs(
            source
                .timeout_secs
                .unwrap_or(900)
                .min(limits::MAX_TIMEOUT_SECS),
        ),
    })?;
    if ended != Ended::Exit(0) {
        return Err(format!(
            "input source `{}` (`{run_cmd}`) ended with {ended:?}; its inputs would be incomplete (logs: {})",
            source.name,
            stderr.display()
        ));
    }
    let path = if source.kind == SourceKind::Record {
        record
    } else {
        stdout
    };
    if source.kind == SourceKind::Record && !path.exists() {
        return Err(format!(
            "input source `{}` recorded nothing to $VIBECHECK_BEHAVIOR_RECORD",
            source.name
        ));
    }
    let bytes = run::read_bounded(&path, limits::MAX_FILE_BYTES)?;
    String::from_utf8(bytes)
        .map_err(|_| format!("input source `{}` printed non-UTF-8", source.name))
}

/// Runs both versions `repeat` times on every input, alternating which goes
/// first, so slow drift (a clock, a cache warming up) hits both.
pub fn run_all(plan: &Plan, ready: &Ready, say: &dyn Fn(&str)) -> Result<(Runs, Runs), String> {
    let mut old: Runs = Vec::new();
    let mut new: Runs = Vec::new();
    let inputs = &ready.gathered.inputs;
    for r in 0..plan.config.repeat as usize {
        let order = if r % 2 == 0 {
            [Side::Old, Side::New]
        } else {
            [Side::New, Side::Old]
        };
        for side in order {
            let copy = if side == Side::Old {
                &ready.old
            } else {
                &ready.new
            };
            say(&format!(
                "run {} of {}: {} code on {} inputs",
                r + 1,
                plan.config.repeat,
                side.name(),
                inputs.len()
            ));
            let results = match plan.config.harness.mode {
                Mode::Each => run_each_all(plan, side, copy, inputs, r)?,
                Mode::Batch => run_batch(plan, side, copy, inputs, r)?,
            };
            if side == Side::Old {
                old.push(results)
            } else {
                new.push(results)
            }
        }
    }
    Ok((old, new))
}

fn run_each_all(
    plan: &Plan,
    side: Side,
    copy: &Copy,
    inputs: &[Input],
    r: usize,
) -> Result<Vec<Result<Value, String>>, String> {
    let mut out = Vec::with_capacity(inputs.len());
    let mut before = copy.status(&plan.config.env.cache_dirs)?;
    for (i, input) in inputs.iter().enumerate() {
        let tag = format!("{}-{r}-{i}", side.name());
        let scratch = plan.work.join("scratch").join(&tag);
        fresh_dir(&scratch)?;
        let file = input_file(plan, input);
        let env = env(
            plan,
            &scratch,
            &[
                (
                    "VIBECHECK_BEHAVIOR_INPUT",
                    file.to_string_lossy().into_owned(),
                ),
                ("VIBECHECK_BEHAVIOR_SOURCE", input.source.clone()),
            ],
        );
        let (stdout, stderr) = (
            plan.work.join("runs").join(format!("{tag}.out")),
            plan.work.join("runs").join(format!("{tag}.err")),
        );
        let ended = run::run(&Request {
            command: &plan.config.harness.run,
            cwd: &copy.path,
            env: &env,
            stdin: Some(&file),
            stdout: &stdout,
            stderr: &stderr,
            timeout: Duration::from_secs(plan.config.harness.timeout_secs),
        });
        let after = copy.status(&plan.config.env.cache_dirs)?;
        let observed = ended.and_then(|ended| {
            let mut obs = Map::new();
            obs.insert("exit".into(), ended_value(ended));
            obs.insert(
                "stdout".into(),
                parse_stdout(
                    plan.config.harness.stdout,
                    &run::read_bounded(&stdout, limits::MAX_OUTPUT_BYTES as u64)?,
                ),
            );
            side_effects(plan, &mut obs, &stderr, &scratch, &before, &after)?;
            Ok(Value::Object(obs))
        });
        out.push(observed);
        before = after;
        fs::remove_dir_all(&scratch).ok();
        fs::remove_file(&stdout).ok();
        fs::remove_file(&stderr).ok();
    }
    Ok(out)
}

fn ended_value(ended: Ended) -> Value {
    match ended {
        Ended::Exit(code) => json!(code),
        Ended::Signal => json!("signal"),
        Ended::Timeout => json!("timeout"),
        Ended::OutputTooLarge => json!("output-too-large"),
    }
}

fn parse_stdout(kind: Stdout, bytes: &[u8]) -> Value {
    let text = String::from_utf8_lossy(bytes);
    match kind {
        Stdout::Lines => Value::Array(text.lines().map(|l| Value::String(l.to_string())).collect()),
        Stdout::Json if text.trim().is_empty() => Value::Null,
        Stdout::Json => json::from_untrusted(&text)
            .unwrap_or_else(|_| json!({ "not_json": text.lines().collect::<Vec<_>>() })),
    }
}

/// stderr (if compared), files the run left in its scratch directory, and
/// files it changed in the code itself.
fn side_effects(
    plan: &Plan,
    obs: &mut Map<String, Value>,
    stderr: &Path,
    scratch: &Path,
    before: &[String],
    after: &[String],
) -> Result<(), String> {
    if plan.config.harness.stderr {
        let bytes = run::read_bounded(stderr, limits::MAX_OUTPUT_BYTES as u64)?;
        obs.insert("stderr".into(), parse_stdout(Stdout::Lines, &bytes));
    }
    let mut files = Map::new();
    for rel in run::list_files(scratch)? {
        let bytes = run::read_bounded(&scratch.join(&rel), limits::MAX_OUTPUT_BYTES as u64)?;
        let shown = match String::from_utf8(bytes) {
            Ok(text) if text.len() <= limits::MAX_INPUT_BYTES => Value::String(text),
            Ok(text) => Value::String(format!("sha256:{}", json::sha256_hex(text.as_bytes()))),
            Err(e) => Value::String(format!("sha256:{}", json::sha256_hex(e.as_bytes()))),
        };
        files.insert(rel, shown);
    }
    obs.insert("files".into(), Value::Object(files));
    let changed: Vec<Value> = after
        .iter()
        .filter(|l| !before.contains(l))
        .map(|l| json!(l))
        .collect();
    obs.insert("code_changes".into(), Value::Array(changed));
    Ok(())
}

fn run_batch(
    plan: &Plan,
    side: Side,
    copy: &Copy,
    inputs: &[Input],
    r: usize,
) -> Result<Vec<Result<Value, String>>, String> {
    let tag = format!("{}-{r}", side.name());
    let scratch = plan.work.join("scratch").join(&tag);
    fresh_dir(&scratch)?;
    let runs = plan.work.join("runs");
    let all = runs.join(format!("{tag}.inputs.jsonl"));
    let outputs = runs.join(format!("{tag}.outputs.jsonl"));
    let lines: Vec<&str> = inputs.iter().map(|i| i.canonical.as_str()).collect();
    run::write_atomic(&all, format!("{}\n", lines.join("\n")).as_bytes())?;
    let env = env(
        plan,
        &scratch,
        &[
            (
                "VIBECHECK_BEHAVIOR_INPUTS",
                all.to_string_lossy().into_owned(),
            ),
            (
                "VIBECHECK_BEHAVIOR_OUTPUTS",
                outputs.to_string_lossy().into_owned(),
            ),
        ],
    );
    let log = plan.out.join("logs").join(format!("batch-{tag}"));
    let (stdout, stderr) = (log.with_extension("out"), log.with_extension("err"));
    let before = copy.status(&plan.config.env.cache_dirs)?;
    let ended = run::run(&Request {
        command: &plan.config.harness.run,
        cwd: &copy.path,
        env: &env,
        stdin: None,
        stdout: &stdout,
        stderr: &stderr,
        timeout: Duration::from_secs(plan.config.harness.timeout_secs),
    })?;
    let after = copy.status(&plan.config.env.cache_dirs)?;
    let mut shared = Map::new();
    shared.insert("exit".into(), ended_value(ended));
    side_effects(plan, &mut shared, &stderr, &scratch, &before, &after)?;
    let written = if outputs.exists() {
        run::read_bounded(&outputs, limits::MAX_FILE_BYTES)?
    } else {
        Vec::new()
    };
    let text = String::from_utf8_lossy(&written);
    let got: Vec<&str> = text.lines().collect();
    if got.len() != inputs.len() {
        let why = format!(
            "the {} code's batch run {} ended with {ended:?} and wrote {} outputs for {} inputs (log: {})",
            side.name(), r + 1, got.len(), inputs.len(), stderr.display()
        );
        return Ok(inputs.iter().map(|_| Err(why.clone())).collect());
    }
    Ok(got
        .iter()
        .map(|line| {
            let mut obs = shared.clone();
            obs.insert("stdout".into(), parse_stdout(Stdout::Json, line.as_bytes()));
            Ok(Value::Object(obs))
        })
        .collect())
}

pub use vibecheck_behavior::judge::{Judge, Judged, Judgment, Verdict};

#[derive(Debug, Clone)]
pub struct InputResult {
    pub input: Input,
    pub verdict: Verdict,
    pub ignored: BTreeSet<String>,
}

impl InputResult {
    pub fn count(&self, want: &Judged) -> usize {
        match &self.verdict {
            Verdict::Compared { judgments, .. } => judgments
                .iter()
                .filter(|j| std::mem::discriminant(&j.judged) == std::mem::discriminant(want))
                .count(),
            Verdict::NotCompared(_) => 0,
        }
    }
}

/// Judges every input with the library's rules, the same code readers use
/// to recompute a comparison from its logs.
pub fn judge_all(
    plan: &Plan,
    inputs: &[Input],
    old: &Runs,
    new: &Runs,
) -> Result<Vec<InputResult>, String> {
    let judge = Judge {
        rules: &plan.rules,
        categories: &plan.categories,
        declared: &plan.declared,
    };
    let mut out = Vec::with_capacity(inputs.len());
    for (i, input) in inputs.iter().enumerate() {
        let pick = |runs: &Runs| -> Vec<Result<Value, String>> {
            runs.iter()
                .map(|r| {
                    r.get(i)
                        .cloned()
                        .unwrap_or_else(|| Err("missing run".into()))
                })
                .collect()
        };
        let (verdict, ignored) = judge.input(&input.source, pick(old), pick(new))?;
        out.push(InputResult {
            input: input.clone(),
            verdict,
            ignored,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stdout_that_is_not_json_is_kept_not_dropped() {
        assert_eq!(parse_stdout(Stdout::Json, b"{\"a\":1}"), json!({"a": 1}));
        assert_eq!(
            parse_stdout(Stdout::Json, b"oops\nline"),
            json!({"not_json": ["oops", "line"]})
        );
        assert_eq!(parse_stdout(Stdout::Json, b"  \n"), Value::Null);
        assert_eq!(parse_stdout(Stdout::Lines, b"a\nb\n"), json!(["a", "b"]));
    }
}
