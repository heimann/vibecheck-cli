//! Turns CI jobs into vibecheck setup steps and checks, step by step, and
//! says plainly what could not be turned: a step is either run the same way,
//! left out for a stated reason that cannot change a result (checkout,
//! caches, uploads), assumed of this machine (toolchains, `sudo` installs),
//! or not translated, which keeps its job from ever being switched off.

use crate::workflow::{Action, CiStep, Defaults, Job, Workflow};

/// What happens to one CI step under vibecheck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fate {
    /// Runs as a vibecheck check.
    Check(Translated),
    /// Runs as a vibecheck setup step (installs dependencies).
    Setup(Translated),
    /// vibecheck checks out the code itself, in a clean worktree.
    Checkout,
    /// Only makes CI faster, such as a cache; nothing to run.
    Speed(String),
    /// Prepares CI's machine; vibecheck uses this machine as it is.
    Machine(String),
    /// Sends something out of CI and decides nothing, such as an upload.
    Outside(String),
    /// Could not be translated; the reason says why.
    Untranslated(String),
    /// CI does not run it in this job: its condition is false here.
    Skipped(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Translated {
    /// The command vibecheck runs.
    pub command: String,
    /// CI's own script, after filling in what vibecheck can, used to find
    /// the step in a vibecheck.toml written by hand.
    pub script: String,
    pub timeout_secs: Option<u64>,
    pub required: bool,
    pub kind: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepPlan {
    /// GitHub's step number in the job (1 is "Set up job").
    pub number: usize,
    pub display: String,
    pub fate: Fate,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Role {
    /// Runs on pushes, pull requests or merge queues: a check vibecheck can take over.
    MergeCheck,
    /// Stays in CI, for the reason given.
    Keep(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobPlan {
    pub workflow: String,
    pub job_id: String,
    /// The name GitHub shows, before matrix values.
    pub display: String,
    pub role: Role,
    pub steps: Vec<StepPlan>,
    pub notes: Vec<String>,
    /// How many matrix combinations CI runs; vibecheck runs the first.
    pub combos: usize,
    /// The combination's values vibecheck runs, as GitHub appends them to the name.
    pub first_combo: Vec<String>,
    /// The name GitHub shows for the combination vibecheck runs: what a
    /// branch protection rule requires.
    pub ci_name: String,
    /// The job's name with `${{ }}` in it, matching its other combinations.
    pub name_template: Option<String>,
}

impl JobPlan {
    /// Whether `name` is one of this job's matrix combinations that
    /// vibecheck does not run.
    pub fn is_other_combo(&self, name: &str) -> bool {
        if name == self.ci_name {
            return false;
        }
        match &self.name_template {
            Some(t) => matches_template(t, name),
            None => {
                !self.first_combo.is_empty()
                    && (name.starts_with(&format!("{} (", self.display))
                        || name.starts_with(&format!("{}: [", self.display)))
            }
        }
    }

    /// Reasons the job is not fully mirrored, one per untranslated step.
    pub fn gaps(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .steps
            .iter()
            .filter_map(|s| match &s.fate {
                Fate::Untranslated(why) => Some(format!("step \"{}\": {why}", s.display)),
                _ => None,
            })
            .collect();
        if self.steps.is_empty() {
            out.push("it has no steps vibecheck can see".into());
        }
        out
    }

    /// The translated commands, setup and checks.
    pub fn translated(&self) -> impl Iterator<Item = (&StepPlan, &Translated)> {
        self.steps.iter().filter_map(|s| match &s.fate {
            Fate::Check(t) | Fate::Setup(t) => Some((s, t)),
            _ => None,
        })
    }
}

/// Reads a local action's `action.yml` (or `.yaml`) by its directory.
/// Reads a file of the repo, by its repo-relative path, at the code being
/// planned: local actions and the version files setup actions name.
pub type ActionSource<'a> = &'a dyn Fn(&str) -> Option<String>;

const MERGE_EVENTS: &[&str] = &["push", "pull_request", "merge_group"];

/// Plans every job of every workflow. `prefer` picks matrix values, such
/// as `node-version=24.x`; otherwise each job runs its first combination.
pub fn plan(
    workflows: &[Workflow],
    actions: ActionSource,
    prefer: &[(String, String)],
) -> Vec<JobPlan> {
    let mut out = Vec::new();
    for w in workflows {
        for j in &w.jobs {
            out.push(plan_job(w, j, actions, prefer));
        }
    }
    out
}

/// `${{ ... }}` in a job name matches any text.
fn matches_template(template: &str, name: &str) -> bool {
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("${{") {
        parts.push(&rest[..start]);
        match rest[start..].find("}}") {
            Some(end) => rest = &rest[start + end + 2..],
            None => return false,
        }
    }
    parts.push(rest);
    let mut at = 0;
    for (i, p) in parts.iter().enumerate() {
        let found = if i == 0 {
            name.starts_with(p).then_some(0)
        } else if i == parts.len() - 1 {
            (name.len() >= at + p.len() && name.ends_with(p)).then(|| name.len() - p.len())
        } else {
            name[at..].find(p).map(|x| x + at)
        };
        match found {
            Some(f) if f >= at => at = f + p.len(),
            _ => return false,
        }
    }
    true
}

fn role(w: &Workflow, j: &Job) -> Role {
    if let Some(why) = &j.keep {
        return Role::Keep(why.clone());
    }
    let merges = w
        .triggers
        .iter()
        .filter(|t| !(w.push_tags_only && *t == "push"))
        .any(|t| MERGE_EVENTS.contains(&t.as_str()));
    if w.push_tags_only && !merges {
        return Role::Keep("a release: runs when a tag is pushed, not on merges".into());
    }
    if !merges {
        return Role::Keep(format!(
            "not a merge check: runs on {}",
            if w.triggers.is_empty() {
                "nothing it names".to_string()
            } else {
                w.triggers.join(", ")
            }
        ));
    }
    if let Some(e) = &j.environment {
        return Role::Keep(format!("deploys (environment {e:?})"));
    }
    Role::MergeCheck
}

struct Scope<'a> {
    w: &'a Workflow,
    j: &'a Job,
    /// Environment from the workflow, the job and the step, later wins.
    env: Vec<(String, String)>,
    /// A composite action's inputs.
    inputs: Vec<(String, String)>,
    /// The matrix combination vibecheck runs.
    combo: &'a [(String, String)],
    /// The repo's files at the code being planned.
    files: ActionSource<'a>,
    /// The steps this step runs among: the job's, or a local action's.
    steps: &'a [CiStep],
}

/// The matrix combination vibecheck runs: `prefer`'s values where they are
/// in the matrix, else each dimension's first. For a matrix of only
/// `include` entries, the first entry `prefer` names and nothing in it
/// contradicts, else the first entry.
fn combo_for(j: &Job, prefer: &[(String, String)]) -> Vec<(String, String)> {
    if let Some(first) = j.include.first() {
        let fits = |e: &&Vec<(String, String)>| {
            let named =
                |(k, v): &(String, String)| e.iter().find(|(ek, _)| ek == k).map(|(_, ev)| ev == v);
            prefer.iter().any(|p| named(p) == Some(true))
                && prefer.iter().all(|p| named(p) != Some(false))
        };
        return j.include.iter().find(fits).unwrap_or(first).clone();
    }
    j.matrix
        .iter()
        .filter_map(|(k, v)| {
            let wanted = prefer.iter().find(|(pk, pv)| pk == k && v.contains(pv));
            wanted
                .map(|(_, pv)| pv.clone())
                .or_else(|| v.first().cloned())
                .map(|x| (k.clone(), x))
        })
        .collect()
}

/// What differs between CI's machine and this one, for a reader.
fn job_notes(j: &Job, combos: usize, combo: &[String], runs_on: &str) -> Vec<String> {
    let mut notes = Vec::new();
    if combos > 1 {
        notes.push(format!(
            "CI runs {combos} matrix combinations; vibecheck runs one, on this machine ({}); pick another with --matrix",
            combo.join(", ")
        ));
    }
    if j.matrix_extra {
        notes.push("its matrix has include/exclude or computed values; vibecheck runs only the first plain combination".into());
    }
    if !runs_on.contains("ubuntu") && !runs_on.is_empty() {
        notes.push(format!(
            "CI runs it on {runs_on}; vibecheck runs it on this machine"
        ));
    }
    if !j.services.is_empty() {
        notes.push(format!(
            "CI starts its services ({}); vibecheck uses the ones on this machine",
            j.services.join(", ")
        ));
    }
    if let Some(c) = &j.container {
        notes.push(format!(
            "CI runs it inside the container {c}; vibecheck runs it on this machine"
        ));
    }
    if let Some(c) = &j.if_cond {
        notes.push(format!(
            "CI runs it only when `{c}`; vibecheck runs it on every change"
        ));
    }
    notes
}

fn plan_steps(
    w: &Workflow,
    j: &Job,
    actions: ActionSource,
    combo: &[(String, String)],
) -> Vec<StepPlan> {
    let mut steps = Vec::new();
    if let Some(why) = &j.unread {
        steps.push(StepPlan {
            number: 1,
            display: "the whole job".into(),
            fate: Fate::Untranslated(why.clone()),
            notes: Vec::new(),
        });
        return steps;
    }
    if let Some(u) = &j.uses {
        steps.push(StepPlan {
            number: 1,
            display: format!("calls {u}"),
            fate: Fate::Untranslated(format!(
                "it calls the reusable workflow {u}, which vibecheck doesn't read yet"
            )),
            notes: Vec::new(),
        });
    }
    let env = job_env(w, j, combo);
    // GitHub numbers steps after "Set up job", and after "Initialize
    // containers" when the job starts services or runs in a container.
    let first = if j.services.is_empty() && j.container.is_none() {
        2
    } else {
        3
    };
    // After a checkout of other code, steps run on code vibecheck lacks.
    let mut on_other_code: Option<String> = None;
    // Steps after files another job made could not be brought in lack them.
    let mut without_files: Option<String> = None;
    for (i, s) in j.steps.iter().enumerate() {
        let number = i + first;
        if let Some(why) = on_other_code.as_ref().or(without_files.as_ref()) {
            steps.push(StepPlan {
                number,
                display: s.display(),
                fate: Fate::Untranslated(format!("it runs after a step that {why}")),
                notes: Vec::new(),
            });
            continue;
        }
        let mut scope = Scope {
            w,
            j,
            env: env.clone(),
            inputs: Vec::new(),
            combo,
            files: actions,
            steps: &j.steps,
        };
        overlay(&mut scope.env, &s.env);
        if let Some(many) = expanded(&scope, s, number, actions) {
            steps.extend(many);
            continue;
        }
        let (fate, notes) = step_fate(&scope, s, &j.defaults);
        on_other_code = checks_out_other_code(s);
        without_files = without_files.or_else(|| needs_files(&fate));
        steps.push(StepPlan {
            number,
            display: fill(&scope, &s.display()).unwrap_or_else(|_| s.display()),
            fate,
            notes,
        });
    }
    if let Some(why) = on_other_code {
        prepares_only(&mut steps, &why);
    }
    steps
}

/// The job's environment: the workflow's, the job's, and on GitLab the
/// matrix values.
fn job_env(w: &Workflow, j: &Job, combo: &[(String, String)]) -> Vec<(String, String)> {
    let mut env = w.env.clone();
    overlay(&mut env, &j.env);
    if w.provider == crate::workflow::Provider::GitLab {
        // GitLab hands matrix values to scripts as variables; CircleCI's
        // are parameters, filled in when the config is read.
        overlay(&mut env, combo);
    }
    env
}

/// A step that stands for several: a local composite action's steps, or
/// the lines it feeds a script that runs each.
fn expanded(sc: &Scope, s: &CiStep, number: usize, actions: ActionSource) -> Option<Vec<StepPlan>> {
    if let Some(path) = s.uses.as_deref().filter(|u| u.starts_with("./")) {
        return Some(composite(sc, s, path, number, actions));
    }
    let fed = s
        .run
        .as_deref()
        .filter(|_| s.uses.is_none())
        .and_then(fed_lines)?;
    Some(fed_steps(sc, s, &fed, number, &sc.j.defaults))
}

/// The steps before a checkout of other code only prepare for comparing
/// the two, such as a tool install: alone they check nothing CI's job
/// checks, so none becomes a vibecheck check.
fn prepares_only(steps: &mut [StepPlan], why: &str) {
    for s in steps.iter_mut() {
        if matches!(s.fate, Fate::Setup(_) | Fate::Check(_)) {
            s.fate = Fate::Untranslated(format!(
                "its job later {why}, so this step only prepares a comparison vibecheck can't make"
            ));
        }
    }
}

fn plan_job(w: &Workflow, j: &Job, actions: ActionSource, prefer: &[(String, String)]) -> JobPlan {
    let combos = if j.include.is_empty() {
        j.matrix
            .iter()
            .map(|(_, v)| v.len().max(1))
            .product::<usize>()
    } else {
        j.include.len()
    };
    let combo = combo_for(j, prefer);
    let first_combo: Vec<String> = combo.iter().map(|(_, v)| v.clone()).collect();
    let bare = Scope {
        w,
        j,
        env: Vec::new(),
        inputs: Vec::new(),
        combo: &combo,
        files: actions,
        steps: &j.steps,
    };
    let template = j.name.clone().filter(|n| n.contains("${{"));
    let display = match &template {
        Some(t) => fill(&bare, t).unwrap_or_else(|_| t.clone()),
        None => j.display(),
    };
    let ci_name = if template.is_none() && !(j.matrix.is_empty() && j.include.is_empty()) {
        if w.provider == crate::workflow::Provider::GitLab {
            // As GitLab names a `parallel: matrix` job.
            format!("{display}: [{}]", first_combo.join(", "))
        } else {
            format!("{display} ({})", first_combo.join(", "))
        }
    } else {
        display.clone()
    };
    let runs_on = fill(&bare, &j.runs_on).unwrap_or_else(|_| j.runs_on.clone());
    JobPlan {
        workflow: w.path.clone(),
        job_id: j.id.clone(),
        display,
        role: role(w, j),
        steps: plan_steps(w, j, actions, &combo),
        notes: job_notes(j, combos, &first_combo, &runs_on),
        combos,
        first_combo,
        ci_name,
        name_template: template,
    }
}

fn overlay(env: &mut Vec<(String, String)>, more: &[(String, String)]) {
    for (k, v) in more {
        env.retain(|(x, _)| x != k);
        env.push((k.clone(), v.clone()));
    }
}

/// A local composite action's steps, inlined under the step that calls it.
fn composite(
    scope: &Scope,
    s: &CiStep,
    path: &str,
    number: usize,
    actions: ActionSource,
) -> Vec<StepPlan> {
    let display = s.display();
    let untranslated = |why: String| {
        vec![StepPlan {
            number,
            display: display.clone(),
            fate: Fate::Untranslated(why),
            notes: Vec::new(),
        }]
    };
    let dir = path.trim_start_matches("./").trim_end_matches('/');
    let Some(src) = ["action.yml", "action.yaml"]
        .iter()
        .find_map(|f| actions(&format!("{dir}/{f}")))
    else {
        return untranslated(format!("cannot read the local action {path}"));
    };
    let action = match crate::workflow::read_action(&src) {
        Ok(a) => a,
        Err(e) => return untranslated(format!("cannot read the local action {path}: {e}")),
    };
    if action.using != "composite" {
        return untranslated(format!(
            "the local action {path} runs with {:?}, not as composite steps",
            action.using
        ));
    }
    let inputs = inputs_for(&action, s);
    let mut out = Vec::new();
    for inner in &action.steps {
        if inner.uses.as_deref().is_some_and(|u| u.starts_with("./")) {
            out.push(StepPlan {
                number,
                display: format!("{display} / {}", inner.display()),
                fate: Fate::Untranslated("a local action inside a local action".into()),
                notes: Vec::new(),
            });
            continue;
        }
        let mut sc = Scope {
            w: scope.w,
            j: scope.j,
            env: scope.env.clone(),
            inputs: inputs.clone(),
            combo: scope.combo,
            files: scope.files,
            steps: &action.steps,
        };
        overlay(&mut sc.env, &inner.env);
        let (fate, notes) = step_fate(&sc, inner, &Defaults::default());
        out.push(StepPlan {
            number,
            display: format!("{display} / {}", inner.display()),
            fate,
            notes,
        });
    }
    out
}

fn inputs_for(action: &Action, s: &CiStep) -> Vec<(String, String)> {
    action
        .inputs
        .iter()
        .map(|(k, default)| {
            let given = s.with.iter().find(|(w, _)| w == k).map(|(_, v)| v.clone());
            (
                k.clone(),
                given.or_else(|| default.clone()).unwrap_or_default(),
            )
        })
        .collect()
}

/// Actions that only make CI faster.
const SPEED: &[&str] = &[
    "actions/cache",
    "actions/cache/restore",
    "actions/cache/save",
    "Swatinem/rust-cache",
    "mozilla-actions/sccache-action",
    "actions/setup-buildx-action",
];

/// Actions that send things out of CI and decide nothing.
const OUTSIDE: &[&str] = &[
    "actions/upload-artifact",
    "codecov/codecov-action",
    "coverallsapp/github-action",
    "actions/upload-pages-artifact",
    "actions/deploy-pages",
    "softprops/action-gh-release",
    "actions/attest-build-provenance",
    "pre-commit-ci/lite-action",
];

/// Actions that install a toolchain, with the input that pins its version
/// and how to check that version on this machine.
const TOOLCHAINS: &[(&str, &str, &str, &str)] = &[
    ("actions/setup-node", "node-version", "node --version", "v"),
    (
        "actions/setup-python",
        "python-version",
        "python3 --version",
        "Python ",
    ),
    (
        "actions/setup-go",
        "go-version",
        "go version",
        "go version go",
    ),
    ("actions/setup-java", "java-version", "", ""),
    ("actions/setup-dotnet", "dotnet-version", "", ""),
    (
        "erlef/setup-beam",
        "elixir-version",
        "elixir -e 'IO.puts(System.version())'",
        "",
    ),
    ("ruby/setup-ruby", "ruby-version", "", ""),
    ("dtolnay/rust-toolchain", "toolchain", "", ""),
    ("actions-rs/toolchain", "toolchain", "", ""),
    ("pnpm/action-setup", "version", "", ""),
    ("oven-sh/setup-bun", "bun-version", "", ""),
    ("denoland/setup-deno", "deno-version", "", ""),
    ("astral-sh/setup-uv", "version", "", ""),
    ("jdx/mise-action", "version", "", ""),
    ("taiki-e/install-action", "tool", "", ""),
    ("goto-bus-stop/setup-zig", "version", "", ""),
    ("mlugg/setup-zig", "version", "", ""),
    ("haskell-actions/setup", "ghc-version", "", ""),
];

/// Actions that wrap one command vibecheck can run directly.
const COMMANDS: &[(&str, &str, &str)] = &[
    ("golangci/golangci-lint-action", "golangci-lint run", "args"),
    (
        "pre-commit/action",
        "pre-commit run --all-files",
        "extra_args",
    ),
];

fn action_name(uses: &str) -> &str {
    uses.split('@').next().unwrap_or(uses)
}

fn step_fate(sc: &Scope, s: &CiStep, job_defaults: &Defaults) -> (Fate, Vec<String>) {
    let mut notes = Vec::new();
    if let Some(why) = &s.unread {
        return (Fate::Untranslated(why.clone()), notes);
    }
    let fate = match (&s.uses, &s.run) {
        (Some(uses), _) => uses_fate(sc, s, uses, &mut notes),
        (None, Some(run)) => run_fate(sc, s, run, job_defaults, &mut notes).unwrap_or_else(|f| f),
        (None, None) => Fate::Untranslated("it has neither run nor uses".into()),
    };
    (fate, notes)
}

/// CI's script with what vibecheck can fill in, or the fate that keeps it
/// from being translated.
fn script_of(sc: &Scope, s: &CiStep, run: &str) -> Result<String, Fate> {
    if let Some(c) = &s.if_cond {
        match condition(c) {
            Cond::Always => {}
            Cond::OnFailure => {
                return Err(Fate::Outside(
                    "runs only after an earlier step failed".into(),
                ))
            }
            Cond::Other => match comparison(sc, c) {
                Some(true) => {}
                Some(false) => {
                    return Err(Fate::Skipped(format!("CI skips it here: `{c}` is false")))
                }
                None => return Err(Fate::Untranslated(format!("CI runs it only when `{c}`"))),
            },
        }
    }
    let script = fill(sc, run).map_err(Fate::Untranslated)?;
    if let Some(fate) = github_files_fate(sc, &script) {
        return Err(fate);
    }
    if puts_tool_on_path(&script) {
        return Err(Fate::Machine(format!(
            "installs a tool on CI's machine and puts it on PATH for later steps (`{}`); vibecheck uses this machine's",
            script.lines().next().unwrap_or("").trim()
        )));
    }
    if let Some(var) = provider_var(sc.w.provider, &script) {
        return Err(Fate::Untranslated(format!(
            "it uses ${var}, which only {} provides",
            sc.w.provider.name()
        )));
    }
    let lines: Vec<&str> = script
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let touches = lines.iter().filter(|l| changes_machine(l)).count();
    if only_sets_up_machine(&script) {
        return Err(Fate::Machine(format!(
            "changes CI's machine (`{}`); vibecheck assumes this machine already has it",
            lines.join("; ")
        )));
    }
    if touches > 0 {
        return Err(Fate::Untranslated(
            "it mixes machine changes such as sudo with other commands".into(),
        ));
    }
    // One level into a repo script the step runs: one that only sets up
    // CI's machine, such as starting its database, is that, not a check.
    if let Some(path) = called_script(&script, s.working_directory.as_deref()) {
        if (sc.files)(&path).is_some_and(|src| only_sets_up_machine(&src)) {
            return Err(Fate::Machine(format!(
                "runs {path}, which only sets up CI's machine (such as sudo and apt-get); vibecheck assumes this machine already has it"
            )));
        }
    }
    Ok(script)
}

/// The fate of a script that writes to a file only GitHub provides.
fn github_files_fate(sc: &Scope, script: &str) -> Option<Fate> {
    let github_files = [
        "GITHUB_ENV",
        "GITHUB_OUTPUT",
        "GITHUB_PATH",
        "GITHUB_STEP_SUMMARY",
    ];
    let var = github_files.iter().find(|v| script.contains(*v))?;
    if github_files
        .iter()
        .all(|v| *v == "GITHUB_OUTPUT" || !script.contains(v))
        && !outputs_read_by_commands(sc.steps)
    {
        return Some(Fate::Machine(
            "it only hands values to CI's own setup steps through $GITHUB_OUTPUT; vibecheck uses this machine as it is".into(),
        ));
    }
    Some(Fate::Untranslated(format!(
        "it writes to ${var}, which only GitHub provides"
    )))
}

/// Some step reads another step's outputs in a command, a variable or a
/// condition, rather than only in a setup action's `with:`.
fn outputs_read_by_commands(steps: &[CiStep]) -> bool {
    let reads = |t: &str| t.contains("steps.") && t.contains(".outputs");
    steps.iter().any(|s| {
        s.run.as_deref().is_some_and(reads)
            || s.if_cond.as_deref().is_some_and(reads)
            || s.env.iter().any(|(_, v)| reads(v))
    })
}

/// `a == b` or `a != b` of values vibecheck knows, as GitHub compares
/// them (ignoring case); `None` for anything else.
fn comparison(sc: &Scope, c: &str) -> Option<bool> {
    let c = c.trim();
    let c = c
        .strip_prefix("${{")
        .and_then(|x| x.strip_suffix("}}"))
        .unwrap_or(c)
        .trim();
    if c.contains("&&") || c.contains("||") {
        return None;
    }
    let (sides, equal) = match (split_top(c, "!=").as_slice(), split_top(c, "==").as_slice()) {
        ([a, b], _) => ((*a, *b), false),
        (_, [a, b]) => ((*a, *b), true),
        _ => return None,
    };
    let a = atom(sc, sides.0.trim()).ok()?.unwrap_or_default();
    let b = atom(sc, sides.1.trim()).ok()?.unwrap_or_default();
    Some(a.eq_ignore_ascii_case(&b) == equal)
}

/// A script fed lines through a here-document, such as
/// `exec ./scripts/ci/run-parallel.sh 4 <<'CHECKS'`, and those lines.
struct Fed {
    script: String,
    lines: Vec<String>,
}

/// The step's script when it is only a repo script fed a here-document.
fn fed_lines(run: &str) -> Option<Fed> {
    let lines: Vec<&str> = run
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let (first, rest) = lines.split_first()?;
    let (call, tag) = first.split_once("<<")?;
    let tag = tag
        .trim()
        .trim_start_matches('-')
        .trim_matches(|c| c == '\'' || c == '"');
    if tag.is_empty() || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let script = call
        .split_whitespace()
        .find(|w| !matches!(*w, "exec" | "bash" | "sh"))?;
    if !script.contains('/') || script.contains('$') {
        return None;
    }
    // The here-document closes on the step's last line.
    let (last, body) = rest.split_last()?;
    if *last != tag || body.contains(&tag) {
        return None;
    }
    Some(Fed {
        script: script.to_string(),
        lines: body.iter().map(|l| (*l).to_string()).collect(),
    })
}

/// A repo-relative path for a script a step names, from its directory.
fn repo_path(script: &str, wd: Option<&str>) -> String {
    let script = script.trim_start_matches("./");
    match wd.map(|d| d.trim_start_matches("./").trim_end_matches('/')) {
        Some(d) if !d.is_empty() && d != "." => format!("{d}/{script}"),
        _ => script.to_string(),
    }
}

/// The repo script a one-command step runs, such as
/// `./scripts/ci/start-postgres.sh`.
fn called_script(script: &str, wd: Option<&str>) -> Option<String> {
    let line = script.trim();
    if line.contains('\n') || ["&&", "||", ";", "|", "$"].iter().any(|s| line.contains(s)) {
        return None;
    }
    let first = line
        .split_whitespace()
        .find(|w| !matches!(*w, "exec" | "bash" | "sh"))?;
    first.contains('/').then(|| repo_path(first, wd))
}

/// Whether a script runs each line it reads as a command, and whether it
/// first takes a `name: ` label off the line, as `${line#*: }` does.
fn follow(sc: &Scope, path: &str) -> Result<bool, String> {
    let src = (sc.files)(path).ok_or_else(|| "vibecheck cannot read it".to_string())?;
    let reads = src.contains("read ");
    let runs = ["bash -c ", "sh -c ", "eval "]
        .iter()
        .any(|r| src.contains(r));
    if !(reads && runs) {
        return Err("it does not plainly run each line it reads as a command".into());
    }
    Ok(src.contains("#*: }"))
}

/// The lines a step feeds a repo script that runs each as a command
/// (often in parallel), each planned as a step of its own.
fn fed_steps(
    sc: &Scope,
    s: &CiStep,
    fed: &Fed,
    number: usize,
    defaults: &Defaults,
) -> Vec<StepPlan> {
    let display = fill(sc, &s.display()).unwrap_or_else(|_| s.display());
    let wd = s
        .working_directory
        .as_deref()
        .or(defaults.working_directory.as_deref());
    let labelled = match follow(sc, &repo_path(&fed.script, wd)) {
        Ok(l) => l,
        Err(why) => {
            return vec![StepPlan {
                number,
                display,
                fate: Fate::Untranslated(format!(
                    "it hands its lines to {}, which vibecheck could not follow: {why}",
                    fed.script
                )),
                notes: Vec::new(),
            }]
        }
    };
    fed.lines
        .iter()
        .map(|line| {
            let (label, command) = match line.split_once(": ") {
                Some((l, c)) if labelled => (l, c),
                _ => (line.as_str(), line.as_str()),
            };
            let mut one = s.clone();
            one.name = Some(label.to_string());
            one.run = Some(command.to_string());
            let (fate, notes) = step_fate(sc, &one, defaults);
            StepPlan {
                number,
                display: format!("{display} / {label}"),
                fate,
                notes,
            }
        })
        .collect()
}

fn command_of(
    sc: &Scope,
    s: &CiStep,
    script: &str,
    job_defaults: &Defaults,
) -> Result<String, Fate> {
    let shell = s
        .shell
        .clone()
        .or_else(|| job_defaults.shell.clone())
        .or_else(|| sc.w.defaults.shell.clone());
    let wd = match s
        .working_directory
        .clone()
        .or_else(|| job_defaults.working_directory.clone())
        .or_else(|| sc.w.defaults.working_directory.clone())
    {
        // Steps start in the checkout, which GitHub calls the workspace.
        Some(d) => {
            let d = fill(sc, &d).map_err(Fate::Untranslated)?;
            match d.strip_prefix("$GITHUB_WORKSPACE") {
                Some("") => None,
                Some(rest) => Some(rest.trim_start_matches('/').to_string()),
                None if d.contains('$') => {
                    return Err(Fate::Untranslated(format!(
                        "its working directory {d} names a variable"
                    )))
                }
                None => Some(d),
            }
        }
        None => None,
    };
    let mut env = Vec::new();
    for (k, v) in &sc.env {
        let v =
            fill(sc, v).map_err(|why| Fate::Untranslated(format!("its variable {k}: {why}")))?;
        if let Some(var) = provider_var(sc.w.provider, &v) {
            return Err(Fate::Untranslated(format!(
                "its variable {k} uses ${var}, which only {} provides",
                sc.w.provider.name()
            )));
        }
        if sc.w.provider != crate::workflow::Provider::GitHub && v.contains('$') {
            // GitLab and CircleCI expand variables inside variables; vibecheck
            // would pass the text as it is.
            return Err(Fate::Untranslated(format!(
                "its variable {k} refers to other variables ({v}), which vibecheck doesn't expand yet"
            )));
        }
        env.push((k.clone(), v));
    }
    command(script, shell.as_deref(), wd.as_deref(), &env).map_err(Fate::Untranslated)
}

fn run_fate(
    sc: &Scope,
    s: &CiStep,
    run: &str,
    job_defaults: &Defaults,
    notes: &mut Vec<String>,
) -> Result<Fate, Fate> {
    let script = script_of(sc, s, run)?;
    let command = command_of(sc, s, &script, job_defaults)?;
    let required = match s
        .continue_on_error
        .as_deref()
        .or(sc.j.continue_on_error.as_deref())
    {
        None | Some("false") => true,
        Some("true") => false,
        Some(other) => {
            notes.push(format!(
                "CI may let it fail (`continue-on-error: {other}`); vibecheck requires it"
            ));
            true
        }
    };
    let timeout_secs = s
        .timeout_minutes
        .or(sc.j.timeout_minutes)
        .map(|m| m.saturating_mul(60).min(3600));
    let setup = script
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .all(installs);
    let t = Translated {
        kind: kind_of(&script).into(),
        command,
        script: script.trim().to_string(),
        timeout_secs,
        required,
    };
    Ok(if setup {
        Fate::Setup(t)
    } else {
        Fate::Check(t)
    })
}

fn checkout_fate(s: &CiStep) -> Fate {
    for (k, v) in &s.with {
        if (k == "submodules" || k == "lfs") && v != "false" {
            return Fate::Untranslated(format!(
                "it checks out with {k}: {v}, which vibecheck's worktree doesn't"
            ));
        }
    }
    match other_code(s) {
        Some(why) => {
            Fate::Untranslated(format!("it {why}; vibecheck runs every step on the change"))
        }
        None => Fate::Checkout,
    }
}

/// For an `actions/checkout` step, what it puts in place of the change.
fn checks_out_other_code(s: &CiStep) -> Option<String> {
    s.uses
        .as_deref()
        .filter(|u| action_name(u) == "actions/checkout")
        .and_then(|_| other_code(s))
}

/// What a checkout step puts in place of the change, if it does: another
/// repository, another ref (such as the base branch, to diff an API
/// against), or a second copy beside it. vibecheck runs every step on the
/// change, so a step comparing the two would compare the change with
/// itself and could never fail.
fn other_code(s: &CiStep) -> Option<String> {
    s.with.iter().find_map(|(k, v)| match k.as_str() {
        "repository" => Some(format!("checks out another repository ({v})")),
        "ref" if !is_the_change(v) => Some(format!("checks out other code (ref: {v})")),
        "path" => Some(format!("checks out a copy into {v}")),
        _ => None,
    })
}

/// A checkout `ref:` that names the code the run tests, not other code.
fn is_the_change(r: &str) -> bool {
    let e: String = r.chars().filter(|c| !c.is_whitespace()).collect();
    [
        "${{github.sha}}",
        "${{github.ref}}",
        "${{github.head_ref}}",
        "${{github.event.pull_request.head.sha}}",
        "${{github.event.pull_request.head.ref}}",
        "${{github.event.merge_group.head_sha}}",
    ]
    .contains(&e.as_str())
}

fn toolchain_fate(
    sc: &Scope,
    s: &CiStep,
    name: &str,
    input: &str,
    probe: &str,
    prefix: &str,
) -> Fate {
    let pinned = s
        .with
        .iter()
        .find(|(k, _)| k == input)
        .map(|(_, v)| v.clone());
    let pinned = pinned
        .and_then(|v| fill(sc, &v).ok())
        .or_else(|| version_from_file(sc, s, name));
    let major = pinned
        .as_deref()
        .map(|v| v.trim_end_matches(".x").trim_end_matches(".*").to_string());
    if let Some(v) = major
        .filter(|v| is_plain_version(v))
        .filter(|_| !probe.is_empty())
    {
        return Fate::Check(version_check(probe, prefix, &v));
    }
    let what = pinned.map_or(String::new(), |v| format!(" {v}"));
    Fate::Machine(format!(
        "{name} installs{what} on CI's machine; vibecheck uses this machine's"
    ))
}

/// Setup actions that read their version from a file: the input naming
/// it, and the tool's name in a `.tool-versions` file.
const VERSION_FILES: &[(&str, &str, &str)] = &[
    ("erlef/setup-beam", "version-file", "elixir"),
    ("actions/setup-node", "node-version-file", "nodejs"),
    ("actions/setup-python", "python-version-file", "python"),
    ("actions/setup-go", "go-version-file", "golang"),
];

/// The version a setup action reads from the file it names, such as
/// `elixir 1.20.5-otp-29` in `.tool-versions` or `go 1.22` in `go.mod`;
/// `None` when the file can't be read here or names no plain version.
fn version_from_file(sc: &Scope, s: &CiStep, name: &str) -> Option<String> {
    let (_, input, tool) = VERSION_FILES.iter().find(|v| v.0 == name)?;
    let path = s.with.iter().find(|(k, _)| k == input).map(|(_, v)| v)?;
    let path = fill(sc, path).ok()?;
    let path = path.trim().trim_start_matches("./");
    if path.is_empty() || path.starts_with('/') || path.split('/').any(|c| c == "..") {
        return None;
    }
    let text = (sc.files)(path)?;
    let lines = || {
        text.lines()
            .map(|l| l.split('#').next().unwrap_or("").trim())
            .filter(|l| !l.is_empty())
    };
    let file = path.rsplit('/').next().unwrap_or(path);
    let raw = match file {
        ".tool-versions" => lines().find_map(|l| {
            let mut w = l.split_whitespace();
            (w.next() == Some(*tool)).then(|| w.next()).flatten()
        })?,
        // setup-go prefers a `toolchain` line, which names another version.
        "go.mod" if lines().any(|l| l.starts_with("toolchain ")) => return None,
        "go.mod" => lines().find_map(|l| l.strip_prefix("go "))?,
        ".nvmrc" | ".node-version" | ".python-version" => lines().next()?,
        _ => return None,
    };
    let v: String = raw
        .trim()
        .trim_start_matches('v')
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    is_plain_version(&v).then_some(v)
}

fn command_action_fate(
    sc: &Scope,
    s: &CiStep,
    name: &str,
    cmd: &str,
    arg: &str,
    notes: &mut Vec<String>,
) -> Fate {
    let extra = s
        .with
        .iter()
        .find(|(k, _)| k == arg)
        .map(|(_, v)| v.clone());
    let script = match extra.as_deref().map(|e| fill(sc, e)) {
        Some(Ok(e)) if !e.trim().is_empty() => format!("{cmd} {}", e.trim()),
        Some(Err(why)) => return Fate::Untranslated(why),
        _ => cmd.to_string(),
    };
    notes.push(format!(
        "{name} runs `{cmd}`; vibecheck runs this machine's"
    ));
    Fate::Check(Translated {
        kind: "static-analysis".into(),
        command: script.clone(),
        script,
        timeout_secs: None,
        required: true,
    })
}

/// What CircleCI's `attach_workspace` or GitHub's download-artifact
/// becomes: a check that the files the jobs it waits for save are there.
/// `files` is set only when every one comes from a job vibecheck runs
/// first in the same checkout; see `other_ci::link_workspaces` and
/// `workflow::link_artifacts`.
fn workspace_fate(s: &CiStep) -> Fate {
    let Some((_, files)) = s.with.iter().find(|(k, _)| k == "files") else {
        return Fate::Untranslated(NEEDS_FILES.into());
    };
    let list: Vec<String> = files
        .lines()
        .map(|f| {
            if f.contains(['*', '?']) {
                f.to_string()
            } else {
                quote(f)
            }
        })
        .collect();
    let script = format!(
        "ls -d -- {} >/dev/null || {{ echo 'vibecheck: files another CI job persists are missing: that job did not run first here'; exit 1; }}",
        list.join(" ")
    );
    Fate::Check(Translated {
        kind: WORKSPACE_KIND.into(),
        command: script.clone(),
        script,
        timeout_secs: None,
        required: true,
    })
}

/// Why the steps after `fate` run without files they need, if they do.
fn needs_files(fate: &Fate) -> Option<String> {
    matches!(fate, Fate::Untranslated(w) if w.starts_with(NEEDS_FILES))
        .then(|| "needs files another CI job made, which vibecheck can't bring in".into())
}

/// How a step that needs another job's files says why it isn't translated.
const NEEDS_FILES: &str = "it needs files another CI job made";

fn uses_fate(sc: &Scope, s: &CiStep, uses: &str, notes: &mut Vec<String>) -> Fate {
    let name = action_name(uses);
    if name == "actions/checkout" || name == "circleci/checkout" {
        return checkout_fate(s);
    }
    match name {
        "circleci/restore_cache" | "circleci/save_cache" => {
            return Fate::Speed(format!("{name} only makes CI faster"))
        }
        "circleci/store_artifacts"
        | "circleci/store_test_results"
        | "circleci/persist_to_workspace" => {
            return Fate::Outside(format!(
                "{name} sends results out of CI and decides nothing"
            ))
        }
        n if n.starts_with("circleci/function:setup-") => {
            return Fate::Machine(format!(
                "{} installs on CI's machine; vibecheck uses this machine's",
                &n["circleci/function:".len()..]
            ))
        }
        "circleci/setup_remote_docker" | "circleci/add_ssh_keys" => {
            return Fate::Machine(format!(
                "{name} sets up CI's machine; vibecheck uses this machine's"
            ))
        }
        "circleci/attach_workspace" => return workspace_fate(s),
        _ => {}
    }
    if SPEED.contains(&name) {
        return Fate::Speed(format!("{name} only makes CI faster"));
    }
    if OUTSIDE.contains(&name) {
        return Fate::Outside(format!(
            "{name} sends results out of CI and decides nothing"
        ));
    }
    if name == "ruby/setup-ruby"
        && s.with
            .iter()
            .any(|(k, v)| k == "bundler-cache" && v == "true")
    {
        return Fate::Setup(Translated {
            command: "bundle install".into(),
            script: "bundle install".into(),
            timeout_secs: None,
            required: true,
            kind: "setup".into(),
        });
    }
    if let Some((_, input, probe, prefix)) = TOOLCHAINS.iter().find(|t| t.0 == name) {
        return toolchain_fate(sc, s, name, input, probe, prefix);
    }
    if let Some((_, cmd, arg)) = COMMANDS.iter().find(|c| c.0 == name) {
        return command_action_fate(sc, s, name, cmd, arg, notes);
    }
    if name == "actions/download-artifact" {
        return workspace_fate(s);
    }
    Fate::Untranslated(format!(
        "it uses the action {name}, which vibecheck can't run; add a [[check]] that does the same by hand"
    ))
}

fn is_plain_version(v: &str) -> bool {
    !v.is_empty()
        && v.split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// A check that this machine's toolchain has CI's version.
fn version_check(probe: &str, prefix: &str, version: &str) -> Translated {
    let tool = probe.split(' ').next().unwrap_or(probe);
    // grep prints the version line when it matches; `1.18` also matches
    // `1.18.3` and `1.18 (OTP 27)`, never `1.180`.
    let pattern = version.replace('.', "[.]");
    let command = format!(
        "{probe} 2>&1 | grep -E '^{prefix}{pattern}([. ]|$)' || {{ echo \"CI uses {tool} {version}\"; exit 1; }}"
    );
    Translated {
        kind: "environment".into(),
        script: command.clone(),
        command,
        timeout_secs: Some(60),
        required: true,
    }
}

enum Cond {
    Always,
    OnFailure,
    Other,
}

fn condition(c: &str) -> Cond {
    let c = c.trim();
    let c = c
        .strip_prefix("${{")
        .and_then(|x| x.strip_suffix("}}"))
        .unwrap_or(c)
        .trim();
    match c {
        "success()" | "always()" | "!cancelled()" | "true" => Cond::Always,
        "failure()" => Cond::OnFailure,
        _ => Cond::Other,
    }
}

/// Fills in `${{ ... }}` that vibecheck can know: matrix values (the first
/// combination), `env.X`, a local action's inputs, and `runner.os`.
fn fill(sc: &Scope, text: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 3..];
        let end = after.find("}}").ok_or("an unclosed ${{")?;
        let expr = after[..end].trim();
        out.push_str(&eval(sc, expr)?);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The first variable in `script` that only `provider` sets, such as
/// `CI_COMMIT_SHA` on GitLab.
fn provider_var(provider: crate::workflow::Provider, script: &str) -> Option<String> {
    let mut rest = script;
    while let Some(i) = rest.find('$') {
        let after = rest[i + 1..].trim_start_matches('{');
        let name: String = after
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if provider.own_vars().iter().any(|p| name.starts_with(p)) {
            return Some(name);
        }
        rest = &rest[i + 1..];
    }
    None
}

/// An expression's value; `None` is null.
type Value = Option<String>;

/// `expr` split at `sep` where it is outside quotes and parentheses.
fn split_top<'e>(expr: &'e str, sep: &str) -> Vec<&'e str> {
    let mut parts = Vec::new();
    let (mut depth, mut quoted, mut from) = (0usize, false, 0);
    let b = expr.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\'' => quoted = !quoted,
            b'(' if !quoted => depth += 1,
            b')' if !quoted => depth = depth.saturating_sub(1),
            _ if !quoted && depth == 0 && expr[i..].starts_with(sep) => {
                parts.push(&expr[from..i]);
                i += sep.len();
                from = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    parts.push(&expr[from..]);
    parts
}

/// Whether GitHub counts `v` as true. `None` when only GitHub knows, such
/// as `false` read from YAML, which could be a string or a boolean.
fn truthy(v: &Value) -> Option<bool> {
    match v.as_deref() {
        None | Some("") => Some(false),
        Some("false" | "0" | "true" | "null") => None,
        Some(_) => Some(true),
    }
}

/// Fills in `||`, `&&`, quoted text, `format()` and what `value_of`
/// knows, without nesting; anything else only GitHub can fill in.
fn eval(sc: &Scope, expr: &str) -> Result<String, String> {
    let unknown = || format!("it uses ${{{{ {expr} }}}}, which only GitHub can fill in");
    let mut or_value: Value = None;
    for alt in split_top(expr, "||") {
        let parts = split_top(alt, "&&");
        let mut and_value: Value = None;
        for (i, part) in parts.iter().enumerate() {
            and_value = operand(sc, part.trim()).map_err(|e| e.unwrap_or_else(unknown))?;
            if i + 1 < parts.len() && !truthy(&and_value).ok_or_else(unknown)? {
                break;
            }
        }
        or_value = and_value;
        if truthy(&or_value).ok_or_else(unknown)? {
            break;
        }
    }
    Ok(or_value.unwrap_or_default())
}

/// One operand: `format('..', args)`, or an `atom`. `Err(None)` when only
/// GitHub can fill it in.
fn operand(sc: &Scope, t: &str) -> Result<Value, Option<String>> {
    let Some(args) = t.strip_prefix("format(").and_then(|x| x.strip_suffix(')')) else {
        return atom(sc, t);
    };
    let parts = split_top(args, ",");
    let first = parts[0].trim();
    let template = match atom(sc, first)? {
        Some(v) if first.starts_with('\'') => v,
        _ => return Err(None),
    };
    let mut values = Vec::new();
    for a in &parts[1..] {
        values.push(atom(sc, a.trim())?.unwrap_or_default());
    }
    format_values(&template, &values).map(Some).ok_or(None)
}

/// Quoted text, `null`, a whole number, or a name `value_of` knows.
fn atom(sc: &Scope, t: &str) -> Result<Value, Option<String>> {
    if let Some(body) = t.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        return Ok(Some(body.replace("''", "'")));
    }
    if t == "null" {
        return Ok(None);
    }
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        return Ok(Some(t.to_string()));
    }
    value_of(sc, t)
}

/// GitHub's `format`: `{0}` is the first value, `{{` and `}}` are braces.
fn format_values(template: &str, values: &[String]) -> Option<String> {
    let mut out = String::new();
    let mut chars = template.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '{' if chars.peek() == Some(&'{') => {
                chars.next();
                out.push('{');
            }
            '}' if chars.peek() == Some(&'}') => {
                chars.next();
                out.push('}');
            }
            '{' => {
                let n: String = chars.by_ref().take_while(|c| *c != '}').collect();
                out.push_str(values.get(n.parse::<usize>().ok()?)?);
            }
            '}' => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

fn value_of(sc: &Scope, expr: &str) -> Result<Value, Option<String>> {
    let simple = !expr.is_empty()
        && expr
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    let unknown = || Err(None);
    if !simple {
        return unknown();
    }
    if let Some(k) = expr.strip_prefix("secrets.") {
        return Err(Some(format!("it needs the secret {k}")));
    }
    if let Some(k) = expr.strip_prefix("matrix.") {
        // A combination vibecheck knows whole has no other keys: GitHub
        // reads a key it lacks as null.
        return match sc.combo.iter().find(|(d, _)| d == k) {
            Some((_, v)) => Ok(Some(v.clone())),
            None if !sc.j.matrix_extra => Ok(None),
            None => unknown(),
        };
    }
    if let Some(k) = expr.strip_prefix("env.") {
        return match sc.env.iter().find(|(d, _)| d == k) {
            Some((_, v)) if !v.contains("${{") => Ok(Some(v.clone())),
            _ => unknown(),
        };
    }
    if let Some(k) = expr.strip_prefix("inputs.") {
        return match sc.inputs.iter().find(|(d, _)| d == k) {
            Some((_, v)) => Ok(Some(v.clone())),
            None => unknown(),
        };
    }
    if expr == "runner.os" {
        return Ok(Some("Linux".into()));
    }
    if expr == "github.workspace" {
        // `command` sets it to the run's checkout.
        return Ok(Some("$GITHUB_WORKSPACE".into()));
    }
    unknown()
}

const MACHINE: &[&str] = &[
    "sudo ",
    "apt-get ",
    "apt ",
    "brew ",
    "choco ",
    "yum ",
    "dnf ",
    "apk ",
    // Install a build tool into the user's home, not the project.
    "mix local.hex",
    "mix local.rebar",
    "corepack enable",
    "gem install bundler",
];

/// The commands of one line, split at `&&` and `;`.
fn parts(line: &str) -> impl Iterator<Item = &str> {
    line.split("&&")
        .flat_map(|p| p.split(';'))
        .map(str::trim)
        .filter(|p| !p.is_empty())
}

/// A CircleCI step that only fetches and runs a tool's installer and adds
/// a directory to PATH through `$BASH_ENV`, as `install-task` steps do.
/// Such a step sets up CI's machine; it decides nothing about the code. Any
/// other use of `$BASH_ENV` is left untranslated, since later steps read it.
fn puts_tool_on_path(script: &str) -> bool {
    let lines: Vec<&str> = script
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let path_export = |l: &str| {
        l.starts_with("echo ")
            && l.contains("export PATH=")
            && [
                ">> \"$BASH_ENV\"",
                ">> $BASH_ENV",
                ">>\"$BASH_ENV\"",
                ">>$BASH_ENV",
            ]
            .iter()
            .any(|e| l.ends_with(e))
    };
    let installer = |l: &str| {
        let fetches = l.contains("curl ") || l.contains("wget ");
        let runs = l.contains("| sh")
            || l.contains("| bash")
            || l.contains("sh -c \"$(curl")
            || l.contains("bash -c \"$(curl");
        fetches && runs && !l.contains("$BASH_ENV")
    };
    lines.iter().any(|l| path_export(l)) && lines.iter().all(|l| path_export(l) || installer(l))
}

/// Some command on the line changes CI's machine.
fn changes_machine(line: &str) -> bool {
    parts(line).any(|p| MACHINE.iter().any(|m| p.starts_with(m)))
}

/// Commands that change CI's machine beyond `MACHINE`'s installs.
const MACHINE_MORE: &[&str] = &[
    "systemctl ",
    "service ",
    "pg_ctlcluster ",
    "pg_createcluster ",
];

/// Commands that only look at CI's machine, as setup scripts do before
/// changing it. `psql` here asks the machine's database server.
const MACHINE_QUERIES: &[&str] = &[
    "command -v ",
    "which ",
    "dpkg ",
    "dpkg-query ",
    "apt-cache ",
    "psql ",
    "pg_isready",
];

/// The commands of a line, split at `&&`, `||` and `;` outside quotes.
fn commands_of(line: &str) -> Vec<&str> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let (mut start, mut i, mut quote) = (0, 0, None);
    while i < b.len() {
        let c = b[i];
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == b'\'' || c == b'"' => quote = Some(c),
            None if c == b';'
                || (i + 1 < b.len() && (&b[i..i + 2] == b"&&" || &b[i..i + 2] == b"||")) =>
            {
                out.push(line[start..i].trim());
                i += if c == b';' { 1 } else { 2 };
                start = i;
                continue;
            }
            None => {}
        }
        i += 1;
    }
    out.push(line[start..].trim());
    out.retain(|p| !p.is_empty());
    out
}

/// `Some(true)` when the command changes CI's machine, `Some(false)` when
/// it only looks at it or is shell glue (a keyword, `echo`, a test, a
/// plain variable), `None` for anything else.
fn machine_command(p: &str) -> Option<bool> {
    let mut p = p.trim();
    for k in ["if ", "elif ", "while ", "until ", "! "] {
        p = p.strip_prefix(k).unwrap_or(p).trim_start();
    }
    if MACHINE.iter().chain(MACHINE_MORE).any(|m| p.starts_with(m)) {
        return Some(true);
    }
    let glue = matches!(
        p,
        "then" | "else" | "fi" | "do" | "done" | "true" | ":" | "echo"
    ) || ["echo ", "set -", "exit", "[ ", "[[ ", "test "]
        .iter()
        .any(|g| p.starts_with(g));
    if glue || MACHINE_QUERIES.iter().any(|q| p.starts_with(q)) {
        return Some(false);
    }
    let (name, value) = p.split_once('=')?;
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    // A variable set from a command: what that command does.
    match value.strip_prefix("$(").and_then(|v| v.rsplit_once(')')) {
        Some((inner, "")) => {
            let mut changes = false;
            for c in commands_of(inner) {
                changes |= machine_command(c)?;
            }
            Some(changes)
        }
        Some(_) => None,
        None => (!value.contains(' ') && !value.contains('`')).then_some(false),
    }
}

/// Every command of the script only looks at or changes CI's machine,
/// and some command changes it: installing packages or starting a
/// database, as setup steps and scripts do. Comments are skipped.
fn only_sets_up_machine(script: &str) -> bool {
    let mut changes = false;
    for line in script
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        for c in commands_of(line) {
            match machine_command(c) {
                Some(ch) => changes |= ch,
                None => return false,
            }
        }
    }
    changes
}

const INSTALLS: &[&str] = &[
    "npm ci",
    "npm install",
    "pnpm install",
    "pnpm i",
    "yarn install",
    "yarn --frozen-lockfile",
    "yarn --immutable",
    "bun install",
    "pip install",
    "pip3 install",
    "python -m pip install",
    "python3 -m pip install",
    "poetry install",
    "uv sync",
    "pipenv install",
    "bundle install",
    "mix deps.get",
    "mix deps.loadpaths",
    "mix deps.compile",
    "cargo fetch",
    "go mod download",
    "composer install",
    // Create and migrate the test database: a repo's own checks often do
    // this inside their test command instead.
    "mix ecto.create",
    "mix ecto.migrate",
    "mix ecto.setup",
];

/// The line only installs dependencies, maybe in a directory and with
/// variables, as `cd web && MIX_ENV=dev mix deps.compile exla` does.
fn installs(line: &str) -> bool {
    let one = |c: &str| {
        c == "yarn"
            || INSTALLS
                .iter()
                .any(|p| c == *p || c.starts_with(&format!("{p} ")))
    };
    let mut any = false;
    for p in parts(line) {
        if p.starts_with("cd ") {
            continue;
        }
        let bare = p
            .split_whitespace()
            .skip_while(|w| {
                w.split_once('=').is_some_and(|(k, _)| {
                    !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
            })
            .collect::<Vec<_>>()
            .join(" ");
        if !one(&bare) {
            return false;
        }
        any = true;
    }
    any
}

fn kind_of(script: &str) -> &'static str {
    let s = script.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| s.contains(w));
    if has(&[
        "lint",
        "fmt",
        "format",
        "credo",
        "clippy",
        "typecheck",
        "tsc",
        "dialyzer",
        "eslint",
        "prettier",
        "mypy",
        "ruff",
        "vet",
        "check",
    ]) {
        "static-analysis"
    } else if has(&["test", "spec", "pytest", "jest", "vitest"]) {
        "test"
    } else if has(&["build", "compile"]) {
        "build"
    } else {
        "check"
    }
}

/// Shell syntax `/bin/sh` may not have, so the script runs under bash.
const BASHISMS: &[&str] = &[
    "[[",
    "source ",
    "<(",
    ">(",
    "function ",
    "$'",
    "shopt",
    "declare ",
    "pipefail",
];

/// Gives a vibecheck run its own global git config, a copy of this
/// machine's kept in the run's worktree git directory, which every step of
/// the run shares, as a CI job's steps share its machine, and which goes
/// with the worktree. CI scripts set the git identity globally, as on CI's
/// throwaway machine (`if [ -n "$CI" ]; then git config --global ...`),
/// and here that would change this machine's for every later commit.
/// The kind of a check that only confirms files another job persisted are
/// there: its failure is the machine's order, not the code's.
pub const WORKSPACE_KIND: &str = "workspace";

/// The command vibecheck runs for a CI script. GitHub runs `run:` with
/// `bash -e` (`bash -eo pipefail` when `shell: bash` is given); vibecheck
/// runs `/bin/sh -c`, so anything more than one simple line goes to bash
/// the way CI ran it. `CI=true`, as GitHub sets it, comes from the config's
/// `[env] set`, and the run's own global git config from verify itself.
pub fn command(
    script: &str,
    shell: Option<&str>,
    wd: Option<&str>,
    env: &[(String, String)],
) -> Result<String, String> {
    let script = script.trim();
    let explicit_bash = matches!(shell, Some(s) if s == "bash" || s.starts_with("bash "));
    let flags = match shell {
        None => "bash -e",
        Some(s) if s == "bash" || s.starts_with("bash ") => "bash -eo pipefail",
        Some("sh") => "sh -e",
        Some(other) => return Err(format!("it runs in {other}, not a POSIX shell")),
    };
    let piped = script.replace("||", "").contains('|');
    let wrap = script.contains('\n')
        || BASHISMS.iter().any(|b| script.contains(b))
        || (explicit_bash && piped);
    let mut out = String::new();
    // GitHub's checkout and its job's temporary directory: the run's
    // checkout, and a directory in the run's own git directory, shared by
    // the run's steps and removed with it.
    let mut github = Vec::new();
    if script.contains("GITHUB_WORKSPACE") {
        github.push("GITHUB_WORKSPACE=\"$PWD\"");
    }
    if script.contains("RUNNER_TEMP") {
        github.push("RUNNER_TEMP=\"$(git rev-parse --absolute-git-dir)/runner-temp\"");
    }
    let mut prefix = String::new();
    if !github.is_empty() {
        prefix = format!("export {}", github.join(" "));
        if script.contains("RUNNER_TEMP") {
            prefix.push_str(" && mkdir -p \"$RUNNER_TEMP\"");
        }
        prefix.push_str(" && ");
    }
    for (k, v) in env {
        if !k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            return Err(format!(
                "its variable name {k:?} is not one a shell can set"
            ));
        }
        out.push_str(if out.is_empty() { "export " } else { " " });
        out.push_str(&format!("{k}={}", quote(v)));
    }
    if !out.is_empty() {
        out.push_str(" && ");
    }
    out.insert_str(0, &prefix);
    if let Some(d) = wd {
        out.push_str(&format!("cd {} && ", quote(d)));
    }
    if wrap {
        out.push_str(&format!("{flags} -c {}", quote(script)));
    } else {
        out.push_str(script);
    }
    Ok(out)
}

/// A shell word: as is when it is plainly safe, else single-quoted.
pub fn quote(s: &str) -> String {
    let safe = !s.is_empty()
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'_' | b'.' | b'/' | b':' | b'@' | b'%' | b'+' | b'=' | b',' | b'-'
                )
        });
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Whitespace collapsed to single spaces.
pub fn norm(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The vibecheck steps that run this CI step, or `None`. A step runs it
/// when it is the command `vibecheck adopt` writes, or when it contains
/// CI's script as a whole command (so `mise exec -- mix test --cover` runs
/// `mix test --cover`, but `mix test --exclude slow` does not run `mix
/// test`). A script of several lines is run when each line is.
pub fn run_by(commands: &[&str], t: &Translated) -> Option<Vec<usize>> {
    if let Some(i) = commands.iter().position(|c| norm(c) == norm(&t.command)) {
        return Some(vec![i]);
    }
    let lines: Vec<&str> = t
        .script
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() <= 1 {
        return commands
            .iter()
            .position(|c| runs_line(c, &t.script))
            .map(|i| vec![i]);
    }
    let mut out = Vec::new();
    for l in lines {
        let i = commands.iter().position(|c| runs_line(c, l))?;
        if !out.contains(&i) {
            out.push(i);
        }
    }
    Some(out)
}

/// A check vibecheck adds, not a CI step: a toolchain's version. A
/// hand-written vibecheck.toml without it still mirrors the job.
pub fn optional(t: &Translated) -> bool {
    t.kind == "environment"
}

/// For a toolchain version check: a vibecheck step that checks the same
/// tool for another version, such as node 26 where this job uses node 22.
/// Such a run says nothing about this job.
pub fn other_version<'a>(commands: &[&'a str], t: &Translated) -> Option<&'a str> {
    if !optional(t) {
        return None;
    }
    // `<probe> 2>&1 | grep ...`, or `v=$(<probe> 2>&1) ...` as adopt wrote
    // them before.
    let probe = t.command.split(" 2>&1").next()?;
    commands
        .iter()
        .find(|c| c.trim_start_matches("v=$(").starts_with(probe) && norm(c) != norm(&t.command))
        .copied()
}

/// npm flags that only quiet its output, so `npm ci --no-audit` still
/// runs CI's `npm ci`. Only flags that change nothing it installs or
/// checks belong here.
const QUIET_FLAGS: [&str; 3] = ["--no-audit", "--no-fund", "--no-progress"];

fn unquieted(s: &str) -> String {
    s.split_whitespace()
        .filter(|w| !QUIET_FLAGS.contains(w))
        .collect::<Vec<_>>()
        .join(" ")
}

fn runs_line(command: &str, script: &str) -> bool {
    let have = unquieted(command);
    let want = unquieted(script);
    let escaped = unquieted(&script.replace('\'', "'\\''"));
    [want, escaped]
        .iter()
        .any(|w| !w.is_empty() && contains_command(&have, w))
}

/// The vibecheck command runs CI's one-line script and then more
/// commands after it, such as a check that grew since CI's commit.
pub fn runs_more(command: &str, t: &Translated) -> bool {
    let script = t.script.trim();
    if script.contains('\n') || norm(command) == norm(&t.command) {
        return false;
    }
    let have = unquieted(command);
    let want = unquieted(script);
    match_end(&have, &want).is_some_and(|end| {
        let rest = have[end..].trim_start_matches(['\'', '"', ' ']);
        rest.starts_with("&&") || rest.starts_with(';')
    })
}

fn contains_command(have: &str, want: &str) -> bool {
    match_end(have, want).is_some()
}

/// Where the first whole-command match of `want` in `have` ends.
fn match_end(have: &str, want: &str) -> Option<usize> {
    let mut from = 0;
    while let Some(i) = have[from..].find(want) {
        let at = from + i;
        let before = have[..at].chars().last();
        let after = have[at + want.len()..].trim_start();
        let starts = before.is_none_or(|c| matches!(c, ' ' | '(' | '\'' | '"' | ';' | '&' | '|'));
        let ends = after.is_empty()
            || ["&&", "||", ";", "|", ")", "'", "\""]
                .iter()
                .any(|e| after.starts_with(e));
        if starts && ends {
            return Some(at + want.len());
        }
        from = at + 1;
        while !have.is_char_boundary(from) {
            from += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workflow::read;

    fn plans(src: &str) -> Vec<JobPlan> {
        let w = read(".github/workflows/ci.yml", src).unwrap();
        plan(&[w], &|_| None, &[])
    }

    #[test]
    fn a_version_file_becomes_a_version_check_only_when_it_names_one() {
        let checks = |action: &str, input: &str, file: &str, text: &str| -> Vec<String> {
            let src = format!(
                "on: push\njobs:\n  t:\n    steps:\n      - uses: {action}@v5\n        with:\n          {input}: {file}\n"
            );
            let w = read(".github/workflows/ci.yml", &src).unwrap();
            let files = |p: &str| (p == file).then(|| text.to_string());
            plan(&[w], &files, &[])[0]
                .translated()
                .map(|(_, t)| t.command.clone())
                .collect()
        };
        let go = checks(
            "actions/setup-go",
            "go-version-file",
            "go.mod",
            "module x\n\ngo 1.22\n",
        );
        let pinned_toolchain = checks(
            "actions/setup-go",
            "go-version-file",
            "go.mod",
            "module x\ngo 1.21\ntoolchain go1.22.3\n",
        );
        let nvm = checks(
            "actions/setup-node",
            "node-version-file",
            ".nvmrc",
            "v20.11.1\n",
        );
        let outside = checks(
            "actions/setup-node",
            "node-version-file",
            "../.nvmrc",
            "20\n",
        );
        assert!(
            go.len() == 1 && go[0].contains("CI uses go 1.22\""),
            "{go:?}"
        );
        assert!(pinned_toolchain.is_empty(), "{pinned_toolchain:?}");
        assert!(
            nvm.len() == 1 && nvm[0].contains("CI uses node 20.11.1\""),
            "{nvm:?}"
        );
        assert!(outside.is_empty(), "{outside:?}");
    }

    #[test]
    fn steps_get_the_fate_they_deserve() {
        let src = "on: [push]\nenv:\n  MIX_ENV: test\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n\
            \x20     - uses: actions/checkout@v4\n      - uses: actions/setup-node@v4\n        with:\n          node-version: '24'\n\
            \x20     - uses: actions/cache@v4\n      - run: sudo apt-get install -y jq\n      - run: npm ci --prefix assets\n\
            \x20     - run: npm test\n        working-directory: assets\n      - run: echo ${{ secrets.TOKEN }}\n\
            \x20     - uses: someone/thing@v1\n      - run: echo hi >> $GITHUB_STEP_SUMMARY\n";
        let p = &plans(src)[0];
        assert_eq!(p.role, Role::MergeCheck);
        let f: Vec<&Fate> = p.steps.iter().map(|s| &s.fate).collect();
        assert_eq!(f[0], &Fate::Checkout);
        assert!(
            matches!(f[1], Fate::Check(t) if t.command.contains("node --version") && t.command.contains("'^v24([. ]|$)'"))
        );
        assert!(matches!(f[2], Fate::Speed(_)));
        assert!(matches!(f[3], Fate::Machine(_)));
        assert!(
            matches!(f[4], Fate::Setup(t) if t.command == "export MIX_ENV=test && npm ci --prefix assets")
        );
        assert!(
            matches!(f[5], Fate::Check(t) if t.command == "export MIX_ENV=test && cd assets && npm test")
        );
        assert!(matches!(f[6], Fate::Untranslated(w) if w.contains("secret TOKEN")));
        assert!(matches!(f[7], Fate::Untranslated(w) if w.contains("someone/thing")));
        assert!(matches!(f[8], Fate::Untranslated(w) if w.contains("GITHUB_STEP_SUMMARY")));
        assert_eq!(p.gaps().len(), 3);
        assert_eq!(
            p.steps[5].number, 7,
            "GitHub numbers steps from 2 after Set up job"
        );
    }

    #[test]
    fn multi_line_scripts_run_under_bash_like_ci() {
        let c = command("a\nb 'q'", None, None, &[]).unwrap();
        assert_eq!(c, "bash -e -c 'a\nb '\\''q'\\'''");
        let piped = command("cargo test | tee log", Some("bash"), None, &[]).unwrap();
        assert!(piped.contains("bash -eo pipefail -c"), "{piped}");
        assert!(command("x", Some("pwsh"), None, &[]).is_err());
    }

    #[test]
    fn matrix_and_conditions() {
        let src = "on: pull_request\njobs:\n  t:\n    runs-on: ${{ matrix.os }}\n    strategy:\n      matrix:\n\
            \x20       os: [ubuntu-latest, macos-latest]\n        py: ['3.11', '3.12']\n    steps:\n\
            \x20     - run: tox -e py${{ matrix.py }}\n      - run: ./diag.sh\n        if: failure()\n\
            \x20     - run: ./only-linux.sh\n        if: matrix.os == 'ubuntu-latest'\n";
        let p = &plans(src)[0];
        assert_eq!(p.combos, 4);
        assert_eq!(p.first_combo, ["ubuntu-latest", "3.11"]);
        assert_eq!(p.ci_name, "t (ubuntu-latest, 3.11)");
        assert!(
            p.is_other_combo("t (macos-latest, 3.12)")
                && !p.is_other_combo("t (ubuntu-latest, 3.11)")
        );
        assert!(matches!(&p.steps[0].fate, Fate::Check(t) if t.script == "tox -e py3.11"));
        assert!(matches!(p.steps[1].fate, Fate::Outside(_)));
        // vibecheck runs the ubuntu-latest combination, where CI runs it too.
        assert!(matches!(&p.steps[2].fate, Fate::Check(t) if t.script == "./only-linux.sh"));
        let w = read(
            "ci.yml",
            &src.replace(
                "  t:\n",
                "  t:\n    name: Test ${{ matrix.py }} on ${{ matrix.os }}\n",
            ),
        )
        .unwrap();
        let prefer = [("py".to_string(), "3.12".to_string())];
        let p = &plan(&[w], &|_| None, &prefer)[0];
        assert_eq!(p.ci_name, "Test 3.12 on ubuntu-latest");
        assert!(matches!(&p.steps[0].fate, Fate::Check(t) if t.script == "tox -e py3.12"));
        assert!(p.is_other_combo("Test 3.11 on macos-latest"));
        assert!(!p.is_other_combo("Lint"));
    }

    #[test]
    fn non_merge_workflows_and_deploys_stay_in_ci() {
        let p = plans("on: [workflow_dispatch]\njobs:\n  a:\n    steps:\n      - run: x\n");
        assert!(matches!(p[0].role, Role::Keep(_)));
        let p = plans("on:\n  push:\n    tags: ['*']\njobs:\n  a:\n    steps:\n      - run: x\n");
        assert!(matches!(&p[0].role, Role::Keep(w) if w.contains("tag")));
        let p = plans("on:\n  push:\n    tags: ['*']\n    branches: [main]\njobs:\n  a:\n    steps:\n      - run: x\n");
        assert_eq!(p[0].role, Role::MergeCheck);
        let p = plans(
            "on: push\njobs:\n  a:\n    environment: production\n    steps:\n      - run: x\n",
        );
        assert!(matches!(&p[0].role, Role::Keep(w) if w.contains("deploys")));
    }

    #[test]
    fn composite_actions_are_inlined_with_their_inputs() {
        let w = read(
            "ci.yml",
            "on: push\njobs:\n  a:\n    steps:\n      - uses: ./.github/actions/setup\n        with:\n          mix-env: dev\n",
        )
        .unwrap();
        let action = "runs:\n  using: composite\n  steps:\n    - uses: erlef/setup-beam@v1\n    - shell: bash\n\
                      \x20     env:\n        MIX_ENV: ${{ inputs.mix-env }}\n      run: |\n        mix deps.get\n        mix deps.loadpaths\n\
                      inputs:\n  mix-env:\n    required: true\n";
        let p = plan(
            &[w],
            &|p| (p == ".github/actions/setup/action.yml").then(|| action.to_string()),
            &[],
        );
        let s = &p[0].steps;
        assert!(matches!(s[0].fate, Fate::Machine(_)));
        assert!(
            matches!(&s[1].fate, Fate::Setup(t) if t.command.contains("MIX_ENV=dev") && t.command.contains("bash -eo pipefail")),
            "{:?}",
            s[1]
        );
        assert_eq!(s[1].number, 2);
    }

    #[test]
    fn a_hand_written_check_runs_a_ci_step_only_as_a_whole_command() {
        let t = Translated {
            command: "export CI=true && mix test --cover".into(),
            script: "mix test --cover".into(),
            timeout_secs: None,
            required: true,
            kind: "test".into(),
        };
        let runs = |c: &str| run_by(&[c], &t).is_some();
        assert!(runs("MIX_ENV=test mise exec -- mix test --cover"));
        assert!(runs("export CI=true &&  mix test --cover"));
        assert!(!runs("mix test --cover --exclude slow"));
        assert!(!runs("xmix test --cover"));
        assert!(runs("cd a && mix test --cover && echo done"));
        let two = Translated {
            command: "export CI=true && bash -e -c 'mix deps.get\nmix deps.loadpaths'".into(),
            script: "mix deps.get\nmix deps.loadpaths".into(),
            ..t
        };
        let hand = [
            "mise exec -- mix deps.get",
            "npm ci",
            "MIX_ENV=test sh -c 'mix deps.loadpaths && mix compile'",
        ];
        assert_eq!(run_by(&hand, &two), Some(vec![0, 2]));
        assert_eq!(run_by(&hand[..2], &two), None, "every line must be run");
    }
}
