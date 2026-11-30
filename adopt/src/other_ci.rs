//! GitLab CI (`.gitlab-ci.yml`) and CircleCI (`.circleci/config.yml`), read
//! into the same `Workflow` shape as a GitHub Actions workflow so the rest
//! of adopt plans and translates them alike. Their results are not read:
//! only GitHub's runs are compared, so their jobs never read safe to switch
//! off. What this cannot read becomes a job or step with the reason, never
//! a guess.

use crate::limits::{MAX_EXTENDS, MAX_INCLUDES, MAX_JOBS, MAX_STEPS};
use crate::workflow::{CiStep, Defaults, Job, Provider, Workflow};
use crate::yaml::{self, Doc, Node, ROOT};

pub const GITLAB_FILE: &str = ".gitlab-ci.yml";
pub const CIRCLECI_FILES: [&str; 2] = [".circleci/config.yml", ".circleci/config.yaml"];

/// Both run on pushes and on merge or pull requests unless a job says otherwise.
fn merge_triggers() -> Vec<String> {
    vec!["push".into(), "pull_request".into()]
}

/// A script as text, or why it is not one.
fn text_of(d: &Doc, id: usize) -> Result<String, String> {
    let not_text = |n: &Node| match n {
        Node::Missing(why) => why.clone(),
        _ => "it is not a list of commands".into(),
    };
    match d.node(id) {
        Node::Str(s) => Ok(s.clone()),
        Node::Seq(items) => {
            // GitLab flattens one level of nested lists, as `- *setup` makes.
            let mut lines = Vec::new();
            for &i in items {
                match d.node(i) {
                    Node::Str(s) => lines.push(s.clone()),
                    Node::Seq(inner) => {
                        for x in inner {
                            lines.push(d.str(*x).ok_or_else(|| not_text(d.node(*x)))?.to_string());
                        }
                    }
                    other => return Err(not_text(other)),
                }
            }
            Ok(lines.join("\n"))
        }
        other => Err(not_text(other)),
    }
}

fn image_of(d: &Doc, id: usize) -> Option<String> {
    d.str(id)
        .or_else(|| d.get_str(id, "name"))
        .map(str::to_string)
}

// ---- GitLab CI ----

const GITLAB_RESERVED: &[&str] = &[
    "stages",
    "variables",
    "default",
    "include",
    "workflow",
    "image",
    "services",
    "before_script",
    "after_script",
    "cache",
    "types",
    "spec",
];

/// Keys a job may take from the top level of the file, as GitLab's old
/// global defaults.
const GITLAB_GLOBAL: &[&str] = &["variables", "image", "services", "before_script"];

/// The maps a job's keys come from, base first: the file's globals,
/// `default:`, what it `extends` (in order, each with its own bases), then
/// the job.
fn gitlab_layers(d: &Doc, job: usize) -> Result<Vec<usize>, String> {
    let mut out = vec![ROOT];
    if let Some(def) = d.get(ROOT, "default") {
        out.push(def);
    }
    // Post-order walk with an explicit stack: bases before what extends them.
    let mut stack = vec![(job, false)];
    let mut steps = 0;
    while let Some((n, expanded)) = stack.pop() {
        steps += 1;
        if steps > MAX_EXTENDS {
            return Err(format!(
                "more than {MAX_EXTENDS} levels of extends, or a loop"
            ));
        }
        if expanded {
            out.push(n);
            continue;
        }
        stack.push((n, true));
        let names = d
            .get(n, "extends")
            .map(|e| d.strings(e))
            .unwrap_or_default();
        for name in names.iter().rev() {
            let base = d
                .get(ROOT, name)
                .ok_or_else(|| format!("it extends {name}, which this file doesn't define"))?;
            stack.push((base, false));
        }
    }
    Ok(out)
}

/// `key`'s value from the last layer that has it.
fn layered(d: &Doc, layers: &[usize], key: &str) -> Option<usize> {
    layers
        .iter()
        .rev()
        .filter(|l| **l != ROOT || GITLAB_GLOBAL.contains(&key))
        .find_map(|l| d.get(*l, key))
}

fn gitlab_vars(d: &Doc, layers: &[usize]) -> Vec<(String, String)> {
    let mut vars: Vec<(String, String)> = Vec::new();
    for l in layers {
        let Some(v) = d.get(*l, "variables") else {
            continue;
        };
        for (k, val) in d.map(v) {
            let value = d
                .str(*val)
                .or_else(|| d.get_str(*val, "value"))
                .unwrap_or("")
                .to_string();
            vars.retain(|(x, _)| x != k);
            vars.push((k.clone(), value));
        }
    }
    vars
}

/// Refs under `only:` or `except:`, as a list or `refs:`.
fn refs(d: &Doc, id: usize) -> Vec<String> {
    match d.get(id, "refs") {
        Some(r) => d.strings(r),
        None => d.strings(id),
    }
}

const NOT_MERGE_REFS: &[&str] = &[
    "tags",
    "schedules",
    "web",
    "triggers",
    "api",
    "pipelines",
    "chat",
];

/// Why a job stays in CI, and when CI runs it, from `when`, `only` and `rules`.
fn gitlab_when(d: &Doc, layers: &[usize]) -> (Option<String>, Option<String>) {
    match layered(d, layers, "when").and_then(|w| d.str(w)) {
        Some("manual") => {
            return (
                Some("a manual job: someone starts it in GitLab".into()),
                None,
            )
        }
        Some("delayed") => return (Some("a delayed job: GitLab starts it later".into()), None),
        Some("never") => return (Some("`when: never`: GitLab never runs it".into()), None),
        _ => {}
    }
    if let Some(e) = layered(d, layers, "environment") {
        let name = image_of(d, e).unwrap_or_default();
        return (Some(format!("deploys (environment {name:?})")), None);
    }
    if let Some(o) = layered(d, layers, "only") {
        let r = refs(d, o);
        if !r.is_empty() && r.iter().all(|x| NOT_MERGE_REFS.contains(&x.as_str())) {
            return (
                Some(format!("not a merge check: runs only on {}", r.join(", "))),
                None,
            );
        }
        if !r.is_empty() {
            return (None, Some(format!("only: {}", r.join(", "))));
        }
    }
    let Some(rules) = layered(d, layers, "rules") else {
        return (None, None);
    };
    let mut conds = Vec::new();
    let mut manual = true;
    for &r in d.seq(rules) {
        let when = d.get_str(r, "when").unwrap_or("on_success");
        if when == "never" {
            continue;
        }
        manual &= when == "manual";
        conds.push(d.get_str(r, "if").unwrap_or("always").to_string());
    }
    if conds.is_empty() {
        return (Some("its rules never run it".into()), None);
    }
    if manual {
        return (
            Some("a manual job: someone starts it in GitLab".into()),
            None,
        );
    }
    let not_merge = |c: &String| {
        (c.contains("CI_COMMIT_TAG") || c.contains("\"schedule\"") || c.contains("'schedule'"))
            && !c.contains("merge_request")
            && !c.contains("!=")
    };
    if conds.iter().all(not_merge) {
        return (
            Some("not a merge check: its rules run it only on tags or schedules".into()),
            None,
        );
    }
    conds.retain(|c| c != "always");
    (
        None,
        (!conds.is_empty()).then(|| format!("rules: {}", conds.join(" or "))),
    )
}

/// `parallel: matrix:` as one combination per entry, in order.
fn gitlab_matrix(d: &Doc, layers: &[usize]) -> Result<Vec<Vec<(String, String)>>, String> {
    let Some(m) = layered(d, layers, "parallel").and_then(|p| d.get(p, "matrix")) else {
        return Ok(Vec::new());
    };
    let mut combos = Vec::new();
    for &entry in d.seq(m) {
        let mut these: Vec<Vec<(String, String)>> = vec![Vec::new()];
        for (k, v) in d.map(entry) {
            let values = d.strings(*v);
            let mut next = Vec::new();
            for c in &these {
                for x in &values {
                    let mut c = c.clone();
                    c.push((k.clone(), x.clone()));
                    next.push(c);
                }
            }
            these = next;
            if these.len() + combos.len() > MAX_JOBS {
                return Err(format!("its matrix has more than {MAX_JOBS} combinations"));
            }
        }
        combos.extend(these.into_iter().filter(|c| !c.is_empty()));
    }
    Ok(combos)
}

/// Why a job publishes something, so stays in CI: GitLab Pages, or a job
/// in a deploy, release or publish stage.
fn gitlab_publishes(d: &Doc, layers: &[usize], id: &str) -> Option<String> {
    if id == "pages" {
        return Some("publishes GitLab Pages".into());
    }
    let stage = layered(d, layers, "stage")
        .and_then(|n| d.str(n))
        .unwrap_or("")
        .to_ascii_lowercase();
    ["deploy", "release", "publish"]
        .iter()
        .any(|p| stage.starts_with(p))
        .then(|| format!("a release or deploy: it runs in the {stage} stage"))
}

fn gitlab_job(d: &Doc, id: &str, node: usize) -> Job {
    let mut job = Job {
        id: id.to_string(),
        ..Job::default()
    };
    let layers = match gitlab_layers(d, node) {
        Ok(l) => l,
        Err(e) => {
            job.unread = Some(e);
            return job;
        }
    };
    let get = |k: &str| layered(d, &layers, k);
    let (keep, if_cond) = gitlab_when(d, &layers);
    job.keep = keep.or_else(|| gitlab_publishes(d, &layers, id));
    job.if_cond = if_cond;
    job.env = gitlab_vars(d, &layers);
    job.container = get("image").and_then(|i| image_of(d, i));
    job.services = get("services")
        .map(|s| d.seq(s).iter().filter_map(|x| image_of(d, *x)).collect())
        .unwrap_or_default();
    match gitlab_matrix(d, &layers) {
        Ok(m) => job.include = m,
        Err(e) => job.unread = Some(e),
    }
    if get("allow_failure").and_then(|a| d.str(a)) == Some("true") {
        job.continue_on_error = Some("true".into());
    }
    if get("trigger").is_some() {
        job.unread = Some(
            "it starts another pipeline (trigger:), which vibecheck adopt doesn't read".into(),
        );
        return job;
    }
    let Some(script) = get("script") else {
        job.unread = Some("it has no script".into());
        return job;
    };
    for (name, key) in [
        ("before_script", Some(get("before_script"))),
        ("script", Some(Some(script))),
    ] {
        let Some(Some(n)) = key else { continue };
        let mut step = CiStep {
            name: Some(name.into()),
            ..CiStep::default()
        };
        match text_of(d, n) {
            Ok(t) => step.run = Some(t),
            Err(why) => step.unread = Some(format!("its {name}: {why}")),
        }
        job.steps.push(step);
    }
    if let Some(a) = get("after_script") {
        // GitLab ignores how after_script ends.
        job.steps.push(CiStep {
            name: Some("after_script".into()),
            run: text_of(d, a).ok(),
            continue_on_error: Some("true".into()),
            ..CiStep::default()
        });
    }
    job
}

/// `src` with each `$[[ inputs.x ]]` filled in from `spec: inputs:`
/// defaults, as GitLab does when nothing overrides them. One without a
/// default is left, and its variable is then not translated.
fn with_input_defaults(src: &str) -> Result<String, String> {
    let d = yaml::parse(src)?;
    let Some(inputs) = d.get(ROOT, "spec").and_then(|s| d.get(s, "inputs")) else {
        return Ok(src.to_string());
    };
    let mut out = src.to_string();
    for (k, v) in d.map(inputs) {
        if let Some(def) = d.get_str(*v, "default") {
            for form in [format!("$[[ inputs.{k} ]]"), format!("$[[inputs.{k}]]")] {
                out = out.replace(&form, def);
            }
        }
    }
    Ok(out)
}

/// Reads a repo file by its repo-relative path, such as one a GitLab CI
/// config includes with `local:`.
pub type RepoFile<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A `local:` include's repo-relative path, or why it can't be read.
fn local_path(p: &str) -> Result<String, String> {
    let rel = p.trim().trim_start_matches('/');
    if rel.contains('*') {
        return Err(format!("{p} (a wildcard include)"));
    }
    if rel.is_empty() || rel.split('/').any(|c| c.is_empty() || c == "..") {
        return Err(format!("{p} (not a plain path in this repo)"));
    }
    Ok(rel.to_string())
}

/// Each `include:` entry of `d`: a local path to read, or what it names
/// that is not read (templates, other projects, remote files, components).
fn includes_of(d: &Doc) -> Vec<Result<String, String>> {
    let Some(inc) = d.get(ROOT, "include") else {
        return Vec::new();
    };
    let items: Vec<usize> = match d.node(inc) {
        Node::Seq(v) => v.clone(),
        _ => vec![inc],
    };
    items
        .iter()
        .map(|&i| {
            if let Some(s) = d.str(i) {
                return if s.starts_with("http://") || s.starts_with("https://") {
                    Err(format!("the remote file {s}"))
                } else {
                    local_path(s)
                };
            }
            if let Some(l) = d.get_str(i, "local") {
                return local_path(l);
            }
            for (key, what) in [
                ("template", "GitLab's template"),
                ("project", "the project"),
                ("remote", "the remote file"),
                ("component", "the component"),
            ] {
                if let Some(v) = d.get_str(i, key) {
                    return Err(format!("{what} {v}"));
                }
            }
            Err("an include vibecheck adopt can't read".into())
        })
        .collect()
}

/// Reads `.gitlab-ci.yml`, with the repo's own files it includes
/// (`local:`, and what those include), merged as GitLab merges them.
pub fn read_gitlab(src: &str, read: RepoFile) -> Result<Workflow, String> {
    let mut d = yaml::parse(&with_input_defaults(src)?)?;
    let mut unread = Vec::new();
    let mut todo: Vec<Result<String, String>> = includes_of(&d);
    todo.reverse();
    let mut seen: Vec<String> = Vec::new();
    while let Some(next) = todo.pop() {
        let path = match next {
            Ok(p) => p,
            Err(what) => {
                unread.push(what);
                continue;
            }
        };
        if seen.contains(&path) {
            continue;
        }
        if seen.len() >= MAX_INCLUDES {
            return Err(format!("more than {MAX_INCLUDES} included files"));
        }
        seen.push(path.clone());
        let Some(text) = read(&path) else {
            unread.push(format!("{path} (not in this repo)"));
            continue;
        };
        let inc = yaml::parse(&with_input_defaults(&text)?).map_err(|e| format!("{path}: {e}"))?;
        let mut more = includes_of(&inc);
        more.reverse();
        todo.extend(more);
        d.include(inc)?;
    }
    let mut jobs = Vec::new();
    if !unread.is_empty() {
        jobs.push(Job {
            id: "included files".into(),
            unread: Some(format!(
                "the file includes {}, which vibecheck adopt doesn't read; their jobs are not here",
                unread.join(", ")
            )),
            ..Job::default()
        });
    }
    for (k, v) in d.map(ROOT) {
        if GITLAB_RESERVED.contains(&k.as_str()) || k.starts_with('.') || d.map(*v).is_empty() {
            continue;
        }
        if jobs.len() >= MAX_JOBS {
            return Err(format!("more than {MAX_JOBS} jobs"));
        }
        jobs.push(gitlab_job(&d, k, *v));
    }
    if jobs.is_empty() {
        return Err("no jobs".into());
    }
    Ok(Workflow {
        provider: Provider::GitLab,
        path: GITLAB_FILE.into(),
        name: "GitLab CI".into(),
        triggers: merge_triggers(),
        push_tags_only: false,
        env: Vec::new(),
        defaults: Defaults::default(),
        jobs,
    })
}

// ---- CircleCI ----

/// Built-in steps and what they become.
const CIRCLE_STEPS: &[(&str, &str)] = &[
    ("checkout", "circleci/checkout"),
    ("restore_cache", "circleci/restore_cache"),
    ("save_cache", "circleci/save_cache"),
    ("store_artifacts", "circleci/store_artifacts"),
    ("store_test_results", "circleci/store_test_results"),
    ("persist_to_workspace", "circleci/persist_to_workspace"),
    ("attach_workspace", "circleci/attach_workspace"),
    ("setup_remote_docker", "circleci/setup_remote_docker"),
    ("add_ssh_keys", "circleci/add_ssh_keys"),
];

/// `text` with `<< parameters.x >>` filled in from `params`; an error for
/// any other `<< ... >>` such as `<< pipeline.git.branch >>`. Other `<<`,
/// such as a heredoc, is left alone.
fn fill_params(text: &str, params: &[(String, String)]) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find("<<") {
        let after = rest[i + 2..].trim_start();
        let is_expr = ["parameters.", "pipeline.", "matrix."]
            .iter()
            .any(|p| after.starts_with(p));
        let Some(end) = after.find(">>").filter(|_| is_expr) else {
            out.push_str(&rest[..i + 2]);
            rest = &rest[i + 2..];
            continue;
        };
        let expr = after[..end].trim();
        let value = expr
            .strip_prefix("parameters.")
            .and_then(|k| params.iter().find(|(p, _)| p == k))
            .map(|(_, v)| v.clone())
            .ok_or_else(|| format!("it uses << {expr} >>, which only CircleCI can fill in"))?;
        out.push_str(&rest[..i]);
        out.push_str(&value);
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Parameters with their defaults, then `given` over them.
fn params_of(d: &Doc, decl: Option<usize>, given: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = decl
        .map(|p| {
            d.map(p)
                .iter()
                .filter_map(|(k, v)| d.get_str(*v, "default").map(|x| (k.clone(), x.to_string())))
                .collect()
        })
        .unwrap_or_default();
    for (k, v) in given {
        out.retain(|(x, _)| x != k);
        out.push((k.clone(), v.clone()));
    }
    out
}

fn circle_run(d: &Doc, v: usize, params: &[(String, String)]) -> CiStep {
    let mut step = CiStep::default();
    let command = match d.node(v) {
        Node::Str(s) => Some(s.clone()),
        _ => {
            step.name = d.get_str(v, "name").map(str::to_string);
            step.working_directory = d.get_str(v, "working_directory").map(str::to_string);
            step.shell = d.get_str(v, "shell").map(str::to_string);
            step.env = d
                .get(v, "environment")
                .map(|e| d.string_map(e))
                .unwrap_or_default();
            step.if_cond = match d.get_str(v, "when") {
                Some("always") => Some("always()".into()),
                Some("on_fail") => Some("failure()".into()),
                _ => None,
            };
            d.get_str(v, "command").map(str::to_string)
        }
    };
    match command.map(|c| fill_params(&c, params)) {
        Some(Ok(c)) => step.run = Some(c),
        Some(Err(e)) => step.unread = Some(e),
        None => step.unread = Some("its run has no command".into()),
    }
    step
}

/// A step's frame: its list, the next item, the parameters in force, and
/// the steps parameters in force, each with the list of steps it holds.
type Frame = (
    Vec<usize>,
    usize,
    Vec<(String, String)>,
    Vec<(String, usize)>,
);

/// The `type: steps` parameters `decl` declares: each with the list the
/// caller gives in `given` (a workflow entry or a command's use), else its
/// default.
fn step_params(d: &Doc, decl: Option<usize>, given: Option<usize>) -> Vec<(String, usize)> {
    let Some(decl) = decl else {
        return Vec::new();
    };
    d.map(decl)
        .iter()
        .filter(|(_, v)| d.get_str(*v, "type") == Some("steps"))
        .filter_map(|(k, v)| {
            let list = given
                .and_then(|g| d.get(g, k))
                .or_else(|| d.get(*v, "default"))?;
            matches!(d.node(list), Node::Seq(_)).then(|| (k.clone(), list))
        })
        .collect()
}

/// The parameter a `steps: << parameters.x >>` step names.
fn steps_param_name(d: &Doc, value: Option<usize>) -> Option<String> {
    let v = d.str(value?)?.trim();
    let inner = v.strip_prefix("<<")?.strip_suffix(">>")?.trim();
    inner.strip_prefix("parameters.").map(str::to_string)
}

/// The steps of `list`, with reusable commands expanded in place, up to
/// `MAX_EXTENDS` deep. An explicit stack, not recursion.
fn circle_steps(
    d: &Doc,
    list: usize,
    params: &[(String, String)],
    steps_given: &[(String, usize)],
    out: &mut Vec<CiStep>,
) -> Result<(), String> {
    let commands = d.get(ROOT, "commands");
    let mut stack: Vec<Frame> = vec![(
        d.seq(list).to_vec(),
        0,
        params.to_vec(),
        steps_given.to_vec(),
    )];
    while let Some((items, at, params, steps_given)) = stack.pop() {
        let Some(&s) = items.get(at) else { continue };
        stack.push((items, at + 1, params.clone(), steps_given.clone()));
        if out.len() >= MAX_STEPS {
            return Err(format!("more than {MAX_STEPS} steps"));
        }
        let (name, value) = match d.node(s) {
            Node::Str(n) => (n.clone(), None),
            Node::Map(e) if e.len() == 1 => (e[0].0.clone(), Some(e[0].1)),
            _ => {
                out.push(CiStep {
                    unread: Some("a step this cannot read".into()),
                    ..CiStep::default()
                });
                continue;
            }
        };
        if name == "run" {
            out.push(circle_run(d, value.unwrap_or(s), &params));
            continue;
        }
        if name == "steps" {
            // The steps the caller passed in run here, as CircleCI inlines them.
            let given = steps_param_name(d, value)
                .and_then(|p| steps_given.iter().find(|(k, _)| *k == p).map(|(_, l)| *l));
            match given {
                Some(l) if stack.len() <= MAX_EXTENDS => {
                    stack.push((d.seq(l).to_vec(), 0, params.clone(), steps_given.clone()));
                }
                Some(_) => {
                    return Err(format!(
                        "steps nested more than {MAX_EXTENDS} deep, or a loop"
                    ))
                }
                None => out.push(other_step(d, &name, value, &params)),
            }
            continue;
        }
        let Some(cmd) = commands.and_then(|c| d.get(c, &name)) else {
            out.push(other_step(d, &name, value, &params));
            continue;
        };
        if stack.len() > MAX_EXTENDS {
            return Err(format!(
                "commands nested more than {MAX_EXTENDS} deep, or a loop"
            ));
        }
        let given = value.map(|v| d.string_map(v)).unwrap_or_default();
        let inner = params_of(d, d.get(cmd, "parameters"), &given);
        let inner_steps = step_params(d, d.get(cmd, "parameters"), value);
        if let Some(steps) = d.get(cmd, "steps") {
            stack.push((d.seq(steps).to_vec(), 0, inner, inner_steps));
        }
    }
    Ok(())
}

/// A step that is not `run` or a reusable command: a built-in step, a
/// function, or a step with the reason vibecheck can't run it.
fn other_step(d: &Doc, name: &str, value: Option<usize>, params: &[(String, String)]) -> CiStep {
    if let Some((_, uses)) = CIRCLE_STEPS.iter().find(|(k, _)| *k == name) {
        let mut step = CiStep {
            uses: Some((*uses).into()),
            ..CiStep::default()
        };
        // What a workspace step names, kept for `link_workspaces`.
        if let Some(v) = value.filter(|_| name.ends_with("_workspace")) {
            for key in ["root", "at", "paths"] {
                let Some(n) = d.get(v, key) else { continue };
                let text = d.strings(n).join("\n");
                match fill_params(&text, params) {
                    Ok(t) => step.with.push((key.to_string(), t)),
                    Err(e) => step.unread = Some(e),
                }
            }
        }
        return step;
    }
    let named = |why: String| CiStep {
        name: Some(name.to_string()),
        unread: Some(why),
        ..CiStep::default()
    };
    if let Some(src) = d.get(ROOT, "functions").and_then(|f| d.get_str(f, name)) {
        if name.starts_with("setup-") {
            return CiStep {
                name: Some(name.to_string()),
                uses: Some(format!("circleci/function:{name}")),
                ..CiStep::default()
            };
        }
        return named(format!(
            "it runs the function {name} from {src}, which vibecheck can't run; add a [[check]] that does the same by hand"
        ));
    }
    named(if name.contains('/') {
        format!("it uses the orb command {name}, which vibecheck can't run; add a [[check]] that does the same by hand")
    } else if name == "when" || name == "unless" {
        "a `when`/`unless` step, whose condition only CircleCI decides".into()
    } else if name == "steps" {
        "it runs steps a steps parameter passes in, and nothing gives that parameter steps".into()
    } else {
        format!("the step {name}, which vibecheck adopt doesn't know")
    })
}

fn at_path(d: &Doc, from: Option<usize>, path: &[&str]) -> Option<Vec<String>> {
    let mut at = from;
    for p in path {
        at = at.and_then(|x| d.get(x, p));
    }
    at.map(|x| d.strings(x))
}

/// Why one workflow entry keeps its job in CI, if it does.
fn entry_keep(
    d: &Doc,
    wf: usize,
    wname: &str,
    cfg: Option<usize>,
    approvals: &[String],
) -> Option<String> {
    let has = |path: &[&str]| at_path(d, cfg, path);
    if d.get(wf, "triggers").is_some() {
        Some(format!(
            "not a merge check: workflow {wname} runs on a schedule"
        ))
    } else if has(&["filters", "branches", "ignore"]).is_some_and(|v| v.iter().any(|x| x == "/.*/"))
    {
        Some("a release: its workflow runs it on tags, not on merges".into())
    } else if has(&["requires"]).is_some_and(|r| r.iter().any(|x| approvals.contains(x))) {
        Some("it waits for a manual approval".into())
    } else {
        // Contexts hold the secrets CircleCI keeps for releases; running the
        // job here would publish with this machine's credentials, or fail.
        has(&["context"]).filter(|c| !c.is_empty()).map(|c| {
            format!(
                "it uses CircleCI's stored secrets (context {}), as releases do",
                c.join(", ")
            )
        })
    }
}

/// The parameters a workflow entry gives its job: plain values, then the
/// first value of each matrix parameter, marked.
fn entry_params(d: &Doc, cfg: Option<usize>) -> Vec<(String, String)> {
    let Some(c) = cfg else {
        return Vec::new();
    };
    let mut given: Vec<(String, String)> = d
        .map(c)
        .iter()
        .filter(|(k, _)| k != "name")
        .filter_map(|(k, v)| d.str(*v).map(|x| (k.clone(), x.to_string())))
        .collect();
    if let Some(n) = d.get_str(c, "name") {
        given.push((NAME_MARK.into(), n.to_string()));
    }
    let m = d.get(c, "matrix").and_then(|m| d.get(m, "parameters"));
    for (k, v) in m.map(|m| d.map(m).to_vec()).unwrap_or_default() {
        if let Some(first) = d.strings(v).first() {
            given.push((k, first.clone()));
            given.push((MATRIX_MARK.into(), String::new()));
        }
    }
    given
}

/// How workflows use a job: kept in CI with the reason, or run on merges
/// under a condition; the parameters given, and the entry giving them.
struct Use {
    keep: Option<String>,
    if_cond: Option<String>,
    given: Vec<(String, String)>,
    entry: Option<usize>,
}

fn circle_use(d: &Doc, job: &str) -> Use {
    let Some(wfs) = d.get(ROOT, "workflows") else {
        return Use {
            keep: Some("no workflows: CircleCI 2.1 runs only jobs a workflow names".into()),
            if_cond: None,
            given: Vec::new(),
            entry: None,
        };
    };
    let mut keep_why = None;
    let mut merge = None;
    let mut given = Vec::new();
    let mut entry = None;
    for (wname, wf) in d.map(wfs) {
        let Some(list) = d.get(*wf, "jobs") else {
            continue;
        };
        let approvals: Vec<String> = d
            .seq(list)
            .iter()
            .filter_map(|e| d.map(*e).first().cloned())
            .filter(|(_, v)| d.get_str(*v, "type") == Some("approval"))
            .map(|(k, _)| k)
            .collect();
        for &e in d.seq(list) {
            let (name, cfg) = match d.node(e) {
                Node::Str(n) => (n.clone(), None),
                Node::Map(m) if m.len() == 1 => (m[0].0.clone(), Some(m[0].1)),
                _ => continue,
            };
            if name != job {
                continue;
            }
            if let Some(w) = entry_keep(d, *wf, wname, cfg, &approvals) {
                keep_why = keep_why.or(Some(w));
                continue;
            }
            let only = at_path(d, cfg, &["filters", "branches", "only"]).unwrap_or_default();
            merge = Some((!only.is_empty()).then(|| format!("branches: {}", only.join(", "))));
            given = entry_params(d, cfg);
            entry = cfg;
        }
    }
    match merge {
        Some(if_cond) => Use {
            keep: None,
            if_cond,
            given,
            entry,
        },
        None => Use {
            keep: Some(
                keep_why.unwrap_or_else(|| "no workflow runs it, so CircleCI never does".into()),
            ),
            if_cond: None,
            given,
            entry,
        },
    }
}

/// Marks parameters that came from a workflow's matrix.
const MATRIX_MARK: &str = " matrix";
/// The `name:` a workflow entry gives its job.
const NAME_MARK: &str = " name";

/// The name CircleCI shows for the job: the entry's `name:`, else for a
/// matrix job its name and each matrix value joined with `-`
/// (`test-linux`), as a template whose `${{ matrix.x }}` adopt fills in;
/// and the matrix, one value each: vibecheck runs the first combination.
fn circle_name(
    id: &str,
    given: &[(String, String)],
) -> (Option<String>, Vec<(String, Vec<String>)>) {
    let matrix: Vec<(String, Vec<String>)> = given
        .windows(2)
        .filter(|w| w[1].0 == MATRIX_MARK)
        .map(|w| (w[0].0.clone(), vec![w[0].1.clone()]))
        .collect();
    let named = given.iter().find(|(k, _)| k == NAME_MARK).map(|(_, v)| {
        let mut t = v.clone();
        for (k, _) in &matrix {
            for form in [format!("<< matrix.{k} >>"), format!("<<matrix.{k}>>")] {
                t = t.replace(&form, &format!("${{{{ matrix.{k} }}}}"));
            }
        }
        t
    });
    let name = named.or_else(|| {
        (!matrix.is_empty()).then(|| {
            let vals: Vec<String> = matrix
                .iter()
                .map(|(k, _)| format!("${{{{ matrix.{k} }}}}"))
                .collect();
            format!("{id}-{}", vals.join("-"))
        })
    });
    (name, matrix)
}

fn circle_job(d: &Doc, id: &str, node: usize) -> Job {
    let Use {
        keep,
        if_cond,
        given,
        entry,
    } = circle_use(d, id);
    let keep = match d.get_str(node, "type") {
        Some("no-op") => Some("a no-op job: it only orders other jobs".into()),
        Some("approval") => Some("a manual approval".into()),
        _ => keep,
    };
    let mut job = Job {
        id: id.to_string(),
        keep,
        if_cond,
        env: d
            .get(node, "environment")
            .map(|e| d.string_map(e))
            .unwrap_or_default(),
        defaults: Defaults {
            shell: Some(d.get_str(node, "shell").unwrap_or("bash").to_string()),
            working_directory: d.get_str(node, "working_directory").map(str::to_string),
        },
        ..Job::default()
    };
    job.matrix_extra = given.iter().any(|(k, _)| k == MATRIX_MARK);
    (job.name, job.matrix) = circle_name(id, &given);
    let params = params_of(d, d.get(node, "parameters"), &given);
    let executor = d
        .get(node, "executor")
        .and_then(|e| d.str(e).or_else(|| d.get_str(e, "name")))
        .map(|e| fill_params(e, &params).unwrap_or_else(|_| e.to_string()));
    let named = executor
        .as_deref()
        .map(|e| (e, d.get(ROOT, "executors").and_then(|x| d.get(x, e))));
    let image_src = match named {
        Some((_, Some(ex))) => Some(ex),
        Some((name, None)) => {
            job.container = Some(name.to_string());
            None
        }
        None => Some(node),
    };
    if let Some(src) = image_src {
        if let Some(images) = d.get(src, "docker") {
            let all: Vec<String> = d
                .seq(images)
                .iter()
                .filter_map(|i| d.get_str(*i, "image").map(str::to_string))
                .collect();
            job.container = all.first().cloned();
            job.services = all.iter().skip(1).cloned().collect();
        } else if d.get(src, "macos").is_some() {
            job.runs_on = "macos".into();
        }
    }
    let Some(steps) = d.get(node, "steps") else {
        job.unread = Some("it has no steps".into());
        return job;
    };
    let steps_given = step_params(d, d.get(node, "parameters"), entry);
    if let Err(e) = circle_steps(d, steps, &params, &steps_given, &mut job.steps) {
        job.unread = Some(e);
    }
    job
}

/// Reads `.circleci/config.yml`.
pub fn read_circleci(path: &str, src: &str) -> Result<Workflow, String> {
    let d = yaml::parse(src)?;
    let jobs_node = d.get(ROOT, "jobs").ok_or("no jobs")?;
    let entries = d.map(jobs_node);
    if entries.len() > MAX_JOBS {
        return Err(format!("more than {MAX_JOBS} jobs"));
    }
    Ok(Workflow {
        provider: Provider::CircleCi,
        path: path.to_string(),
        name: "CircleCI".into(),
        triggers: merge_triggers(),
        push_tags_only: false,
        env: Vec::new(),
        defaults: Defaults::default(),
        jobs: link_workspaces(
            &d,
            entries.iter().map(|(k, v)| circle_job(&d, k, *v)).collect(),
        ),
    })
}

/// Where a workspace step's `root` or `at` is, relative to the checkout,
/// for a job in CircleCI's default directory; `None` outside it.
fn in_checkout(p: &str) -> Option<String> {
    let p = p.trim().trim_end_matches('/');
    let rel = if p.is_empty() || p == "." || p == "~/project" {
        ""
    } else if let Some(r) = p.strip_prefix("~/project/") {
        r
    } else if p.starts_with('/') || p.starts_with('~') || p.starts_with('$') {
        return None;
    } else {
        p.strip_prefix("./").unwrap_or(p)
    };
    if rel.split('/').any(|c| c == "..") {
        return None;
    }
    Some(rel.to_string())
}

/// The jobs `id` waits for, directly or through others, in any workflow.
fn upstream(d: &Doc, id: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut todo = vec![id.to_string()];
    while let Some(j) = todo.pop() {
        let entry = circle_use(d, &j).entry;
        for r in at_path(d, entry, &["requires"]).unwrap_or_default() {
            if r != id && !seen.contains(&r) && seen.len() < MAX_JOBS {
                todo.push(r.clone());
                seen.push(r);
            }
        }
    }
    seen
}

/// Gives each `attach_workspace` the files the jobs it waits for persist,
/// as a check that they are there: vibecheck runs checks one at a time in
/// one checkout, in config.yml's job order, so a job listed earlier has
/// made them. Anything else stays untranslated, with why.
fn link_workspaces(d: &Doc, mut jobs: Vec<Job>) -> Vec<Job> {
    let snapshot = jobs.clone();
    for (ix, job) in jobs.iter_mut().enumerate() {
        let attaches = job
            .steps
            .iter()
            .any(|s| s.uses.as_deref() == Some("circleci/attach_workspace"));
        if !attaches {
            continue;
        }
        let ups = upstream(d, &job.id);
        let wd_ok = |j: &Job| {
            j.defaults
                .working_directory
                .as_deref()
                .is_none_or(|w| in_checkout(w).is_some_and(|r| r.is_empty()))
        };
        let mut files: Result<Vec<String>, String> = Ok(Vec::new());
        for (pix, p) in snapshot
            .iter()
            .enumerate()
            .filter(|(_, j)| ups.contains(&j.id))
        {
            for s in p
                .steps
                .iter()
                .filter(|s| s.uses.as_deref() == Some("circleci/persist_to_workspace"))
            {
                let with = |k: &str| s.with.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
                let Ok(list) = &mut files else { break };
                let root = with("root").unwrap_or_default();
                let why = if pix > ix {
                    Some(format!("the job {} that makes its files comes after it in config.yml, and vibecheck runs checks in that order", p.id))
                } else if !wd_ok(p) || !wd_ok(job) {
                    Some("its jobs run in another working_directory than the checkout".into())
                } else if s.unread.is_some() || in_checkout(&root).is_none() {
                    Some(format!(
                        "the job {} persists files from outside the checkout (`{root}`)",
                        p.id
                    ))
                } else {
                    None
                };
                if let Some(w) = why {
                    files = Err(w);
                    break;
                }
                let base = in_checkout(&root).unwrap_or_default();
                for path in with("paths")
                    .unwrap_or_default()
                    .lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                {
                    let ok = !path.contains("**")
                        && !path.starts_with('/')
                        && !path.split('/').any(|c| c == "..")
                        && path
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || b"._-/*?".contains(&b));
                    if !ok {
                        files = Err(format!(
                            "the job {} persists `{path}`, a path vibecheck adopt can't check",
                            p.id
                        ));
                        break;
                    }
                    let f = if base.is_empty() {
                        path.trim_start_matches("./").to_string()
                    } else {
                        format!("{base}/{path}")
                    };
                    list.push(f);
                }
            }
        }
        for s in job.steps.iter_mut().filter(|s| {
            s.uses.as_deref() == Some("circleci/attach_workspace") && s.unread.is_none()
        }) {
            let at = s
                .with
                .iter()
                .find(|(k, _)| k == "at")
                .map(|(_, v)| v.clone())
                .unwrap_or_default();
            match &files {
                Err(w) => s.unread = Some(format!("it needs files another CI job made: {w}")),
                Ok(_) if in_checkout(&at).is_none_or(|r| !r.is_empty()) => {
                    s.unread = Some(format!("it needs files another CI job made, attached outside the checkout (`{at}`)"))
                }
                Ok(f) if f.is_empty() => {
                    s.unread = Some("it needs files another CI job made, and no job it waits for persists any".into())
                }
                Ok(f) => s.with.push(("files".into(), f.join("\n"))),
            }
        }
    }
    jobs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gitlab_jobs_with_extends_rules_and_matrix() {
        let src = "stages: [test, deploy]\nvariables:\n  MIX_ENV: test\n.base: &base\n  image: elixir:1.18\n  before_script:\n    - mix deps.get\n\
                   test:\n  <<: *base\n  services: [postgres:16]\n  script:\n    - mix test\n\
                   lint:\n  extends: .base\n  variables:\n    MIX_ENV: dev\n  script: mix format --check-formatted\n\
                   matrix:\n  parallel:\n    matrix:\n      - OTP: ['26', '27']\n  script: ./t.sh\n\
                   deploy:\n  stage: deploy\n  environment: production\n  script: ./deploy.sh\n\
                   release:\n  rules:\n    - if: $CI_COMMIT_TAG\n  script: ./release.sh\n\
                   child:\n  trigger:\n    include: other.yml\n";
        let w = read_gitlab(src, &|_| None).unwrap();
        let job = |n: &str| w.jobs.iter().find(|j| j.id == n).unwrap();
        let t = job("test");
        assert_eq!(t.container.as_deref(), Some("elixir:1.18"));
        assert_eq!(t.services, ["postgres:16"]);
        assert_eq!(t.steps[0].run.as_deref(), Some("mix deps.get"));
        assert_eq!(t.steps[1].run.as_deref(), Some("mix test"));
        assert_eq!(
            job("lint").env,
            [("MIX_ENV".to_string(), "dev".to_string())]
        );
        assert_eq!(job("lint").steps.len(), 2);
        assert_eq!(job("matrix").include.len(), 2);
        assert!(job("deploy")
            .keep
            .as_deref()
            .unwrap()
            .contains("production"));
        assert!(job("release").keep.is_some());
        assert!(job("child").unread.is_some());
        assert!(w.jobs.iter().all(|j| j.id != ".base" && j.id != "stages"));
    }

    #[test]
    fn circleci_steps_commands_and_workflows() {
        let src = "version: 2.1\norbs:\n  node: circleci/node@5\ncommands:\n  install:\n    parameters:\n      dir:\n        type: string\n        default: web\n    steps:\n      - run: cd << parameters.dir >> && npm ci\n\
                   jobs:\n  test:\n    docker:\n      - image: cimg/node:22.0\n      - image: cimg/postgres:16.0\n    steps:\n      - checkout\n      - restore_cache:\n          keys: [v1]\n      - install\n      - run:\n          name: Tests\n          command: npm test\n      - run: echo << pipeline.git.branch >>\n      - node/install-packages\n\
                   \x20 deploy:\n    docker:\n      - image: cimg/base:stable\n    steps:\n      - run: ./deploy.sh\n\
                   \x20 orphan:\n    docker:\n      - image: x\n    steps:\n      - run: true\n\
                   workflows:\n  main:\n    jobs:\n      - test\n      - hold:\n          type: approval\n      - deploy:\n          requires: [test, hold]\n";
        let w = read_circleci(".circleci/config.yml", src).unwrap();
        let job = |n: &str| w.jobs.iter().find(|j| j.id == n).unwrap();
        let t = job("test");
        assert!(t.keep.is_none());
        assert_eq!(t.container.as_deref(), Some("cimg/node:22.0"));
        assert_eq!(t.services, ["cimg/postgres:16.0"]);
        let s = &t.steps;
        assert_eq!(s[0].uses.as_deref(), Some("circleci/checkout"));
        assert_eq!(s[2].run.as_deref(), Some("cd web && npm ci"));
        assert_eq!(s[3].name.as_deref(), Some("Tests"));
        assert!(s[4]
            .unread
            .as_deref()
            .unwrap()
            .contains("pipeline.git.branch"));
        assert!(s[5].unread.as_deref().unwrap().contains("orb command"));
        assert!(job("deploy").keep.as_deref().unwrap().contains("approval"));
        assert!(job("orphan").keep.is_some());
    }

    #[test]
    fn gitlab_reads_the_files_it_includes_merged_as_gitlab_does() {
        let main = "include:\n  - local: ci/base.yml\n  - template: Jobs/SAST.gitlab-ci.yml\n\
                    variables:\n  MODE: strict\nunit:\n  extends: .go\n  script: go test ./...\n\
                    lint:\n  rules:\n    - when: always\n";
        let base = "include: /ci/more.yml\nvariables:\n  MODE: loose\n  GOFLAGS: -mod=mod\n\
                    .go:\n  image: golang\nlint:\n  script: golangci-lint run\n  rules:\n    - when: never\n";
        let more = "vet:\n  script: go vet ./...\n";
        let read = |p: &str| match p {
            "ci/base.yml" => Some(base.to_string()),
            "ci/more.yml" => Some(more.to_string()),
            _ => None,
        };
        let w = read_gitlab(main, &read).unwrap();
        let job = |n: &str| w.jobs.iter().find(|j| j.id == n).unwrap();
        // The including file's value wins; maps merge key by key.
        assert!(job("unit").env.contains(&("MODE".into(), "strict".into())));
        assert!(job("unit")
            .env
            .contains(&("GOFLAGS".into(), "-mod=mod".into())));
        assert_eq!(job("unit").container.as_deref(), Some("golang"));
        assert_eq!(
            job("lint").steps[0].run.as_deref(),
            Some("golangci-lint run")
        );
        assert!(job("lint").keep.is_none(), "the including file's rules win");
        assert_eq!(job("vet").steps[0].run.as_deref(), Some("go vet ./..."));
        let unread = job("included files").unread.clone().unwrap();
        assert!(
            unread.contains("GitLab's template Jobs/SAST.gitlab-ci.yml"),
            "{unread}"
        );
        assert!(!unread.contains("base.yml"), "{unread}");
    }

    #[test]
    fn gitlab_inputs_take_their_defaults() {
        let src =
            "spec:\n  inputs:\n    v:\n      default: '1.2'\n    w:\n      type: string\n---\n\
                   variables:\n  A: $[[ inputs.v ]]\n  B: $[[ inputs.w ]]\nt:\n  script: ./t.sh\n";
        let w = read_gitlab(src, &|_| None).unwrap();
        let t = w.jobs.iter().find(|j| j.id == "t").unwrap();
        assert_eq!(t.env[0], ("A".to_string(), "1.2".to_string()));
        assert_eq!(t.env[1].1, "$[[ inputs.w ]]");
    }

    #[test]
    fn heredocs_are_not_parameters() {
        assert_eq!(
            fill_params("cat <<EOF\nx\nEOF", &[]).unwrap(),
            "cat <<EOF\nx\nEOF"
        );
        assert!(fill_params("<< parameters.nope >>", &[]).is_err());
    }
}
