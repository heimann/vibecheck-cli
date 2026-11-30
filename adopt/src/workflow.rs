//! A CI file as read from its YAML: a GitHub Actions workflow, a local
//! composite action, or (through `other_ci`) a GitLab CI or CircleCI
//! config in the same shape. Only the parts that decide what runs are kept.

use crate::limits::{MAX_JOBS, MAX_STEPS};
use crate::yaml::{self, Doc, Node, ROOT};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Defaults {
    pub shell: Option<String>,
    pub working_directory: Option<String>,
}

/// Which CI a file is for. Only GitHub's results can be read and compared.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Provider {
    #[default]
    GitHub,
    GitLab,
    CircleCi,
}

impl Provider {
    pub fn name(self) -> &'static str {
        match self {
            Provider::GitHub => "GitHub Actions",
            Provider::GitLab => "GitLab CI",
            Provider::CircleCi => "CircleCI",
        }
    }

    /// The prefix of the variables only this CI sets, such as `CI_COMMIT_SHA`.
    pub fn own_vars(self) -> &'static [&'static str] {
        match self {
            Provider::GitHub => &[],
            Provider::GitLab => &["CI_", "GITLAB_"],
            Provider::CircleCi => &["CIRCLE_", "BASH_ENV"],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Workflow {
    pub provider: Provider,
    /// Repo-relative, such as `.github/workflows/ci.yml`.
    pub path: String,
    pub name: String,
    /// Event names under `on:`.
    pub triggers: Vec<String>,
    /// `on: push` names only tags: releases, not merges.
    pub push_tags_only: bool,
    pub env: Vec<(String, String)>,
    pub defaults: Defaults,
    pub jobs: Vec<Job>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Job {
    pub id: String,
    pub name: Option<String>,
    pub runs_on: String,
    pub if_cond: Option<String>,
    pub env: Vec<(String, String)>,
    pub defaults: Defaults,
    pub services: Vec<String>,
    pub container: Option<String>,
    /// Each matrix dimension and its values, in order.
    pub matrix: Vec<(String, Vec<String>)>,
    /// The matrix has `include`, `exclude`, or values only GitHub can expand.
    pub matrix_extra: bool,
    /// A matrix of only `include` entries: each entry is one combination.
    pub include: Vec<Vec<(String, String)>>,
    /// Why this job stays in CI whatever its triggers, such as a manual job.
    pub keep: Option<String>,
    /// Why none of this job can be translated, such as a child pipeline.
    pub unread: Option<String>,
    pub environment: Option<String>,
    /// A reusable workflow this job calls instead of having steps.
    pub uses: Option<String>,
    pub steps: Vec<CiStep>,
    pub timeout_minutes: Option<u64>,
    pub continue_on_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CiStep {
    pub name: Option<String>,
    pub uses: Option<String>,
    pub run: Option<String>,
    pub with: Vec<(String, String)>,
    pub env: Vec<(String, String)>,
    pub working_directory: Option<String>,
    pub shell: Option<String>,
    pub if_cond: Option<String>,
    pub continue_on_error: Option<String>,
    pub timeout_minutes: Option<u64>,
    /// Why this step cannot be translated, when the reader already knows.
    pub unread: Option<String>,
}

impl Job {
    /// The name GitHub shows for the job, before any matrix values.
    pub fn display(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.id.clone())
    }
}

impl CiStep {
    /// The name GitHub shows for the step.
    pub fn display(&self) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        if let Some(u) = &self.uses {
            return format!("Run {u}");
        }
        let first = self
            .run
            .as_deref()
            .unwrap_or("")
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim();
        format!("Run {first}")
    }
}

/// A local composite action (`uses: ./path`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub using: String,
    /// Each input and its default.
    pub inputs: Vec<(String, Option<String>)>,
    pub steps: Vec<CiStep>,
}

fn opt(d: &Doc, id: usize, key: &str) -> Option<String> {
    d.get_str(id, key).map(str::to_string)
}

fn defaults(d: &Doc, id: usize) -> Defaults {
    let run = d.get(id, "defaults").and_then(|x| d.get(x, "run"));
    Defaults {
        shell: run.and_then(|r| opt(d, r, "shell")),
        working_directory: run.and_then(|r| opt(d, r, "working-directory")),
    }
}

fn env(d: &Doc, id: usize) -> Vec<(String, String)> {
    d.get(id, "env")
        .map(|e| d.string_map(e))
        .unwrap_or_default()
}

fn minutes(d: &Doc, id: usize) -> Option<u64> {
    d.get_str(id, "timeout-minutes")
        .and_then(|s| s.parse().ok())
}

fn steps(d: &Doc, id: usize) -> Result<Vec<CiStep>, String> {
    let Some(list) = d.get(id, "steps") else {
        return Ok(Vec::new());
    };
    let items = d.seq(list);
    if items.len() > MAX_STEPS {
        return Err(format!("more than {MAX_STEPS} steps"));
    }
    let mut out = Vec::with_capacity(items.len());
    for &s in items {
        out.push(CiStep {
            name: opt(d, s, "name"),
            uses: opt(d, s, "uses"),
            run: opt(d, s, "run"),
            with: d
                .get(s, "with")
                .map(|w| d.string_map(w))
                .unwrap_or_default(),
            env: env(d, s),
            working_directory: opt(d, s, "working-directory"),
            shell: opt(d, s, "shell"),
            if_cond: opt(d, s, "if"),
            continue_on_error: opt(d, s, "continue-on-error"),
            timeout_minutes: minutes(d, s),
            unread: None,
        });
    }
    Ok(out)
}

fn triggers(d: &Doc) -> Vec<String> {
    let Some(on) = d.get(ROOT, "on").or_else(|| d.get(ROOT, "true")) else {
        return Vec::new();
    };
    match d.node(on) {
        Node::Map(entries) => entries.iter().map(|(k, _)| k.clone()).collect(),
        _ => d.strings(on),
    }
}

fn push_tags_only(d: &Doc) -> bool {
    let Some(push) = d.get(ROOT, "on").and_then(|on| d.get(on, "push")) else {
        return false;
    };
    let has = |k: &str| d.get(push, k).is_some();
    (has("tags") || has("tags-ignore")) && !has("branches") && !has("branches-ignore")
}

type Matrix = (Vec<(String, Vec<String>)>, bool, Vec<Vec<(String, String)>>);

/// Each `include` entry, when the matrix has nothing else and every value
/// is plain text; `None` otherwise.
fn include_only(d: &Doc, m: usize) -> Option<Vec<Vec<(String, String)>>> {
    let [(k, list)] = d.map(m) else {
        return None;
    };
    if k != "include" {
        return None;
    }
    let mut out = Vec::new();
    for &e in d.seq(*list) {
        let entry = d.map(e);
        if entry.is_empty() || entry.iter().any(|(_, v)| d.str(*v).is_none()) {
            return None;
        }
        out.push(d.string_map(e));
    }
    (!out.is_empty()).then_some(out)
}

fn matrix(d: &Doc, job: usize) -> Matrix {
    let Some(m) = d.get(job, "strategy").and_then(|s| d.get(s, "matrix")) else {
        return (Vec::new(), false, Vec::new());
    };
    if d.str(m).is_some() {
        return (Vec::new(), true, Vec::new());
    }
    if let Some(include) = include_only(d, m) {
        return (Vec::new(), false, include);
    }
    let mut dims = Vec::new();
    let mut extra = false;
    for (k, v) in d.map(m) {
        if k == "include" || k == "exclude" {
            extra = true;
            continue;
        }
        let values = d.strings(*v);
        if values.is_empty() || values.len() != d.seq(*v).len().max(1) {
            extra = true;
        }
        dims.push((k.clone(), values));
    }
    (dims, extra, Vec::new())
}

/// Reads one workflow file.
pub fn read(path: &str, src: &str) -> Result<Workflow, String> {
    let d = yaml::parse(src)?;
    let jobs_node = d.get(ROOT, "jobs").ok_or("no jobs")?;
    let entries = d.map(jobs_node);
    if entries.len() > MAX_JOBS {
        return Err(format!("more than {MAX_JOBS} jobs"));
    }
    let mut jobs = Vec::with_capacity(entries.len());
    for (id, j) in entries {
        let (matrix, matrix_extra, include) = matrix(&d, *j);
        let environment = d.get(*j, "environment").map(|e| {
            d.str(e)
                .map(str::to_string)
                .or_else(|| d.get_str(e, "name").map(str::to_string))
                .unwrap_or_default()
        });
        let container = d.get(*j, "container").map(|c| {
            d.str(c)
                .or_else(|| d.get_str(c, "image"))
                .unwrap_or("")
                .to_string()
        });
        jobs.push(Job {
            id: id.clone(),
            name: opt(&d, *j, "name"),
            runs_on: d
                .get(*j, "runs-on")
                .map(|r| d.strings(r).join(", "))
                .unwrap_or_default(),
            if_cond: opt(&d, *j, "if"),
            env: env(&d, *j),
            defaults: defaults(&d, *j),
            services: d
                .get(*j, "services")
                .map(|s| d.map(s).iter().map(|(k, _)| k.clone()).collect())
                .unwrap_or_default(),
            container,
            matrix,
            matrix_extra,
            include,
            keep: None,
            unread: None,
            environment,
            uses: opt(&d, *j, "uses"),
            steps: steps(&d, *j).map_err(|e| format!("job {id}: {e}"))?,
            timeout_minutes: minutes(&d, *j),
            continue_on_error: opt(&d, *j, "continue-on-error"),
        });
    }
    link_artifacts(&d, entries, &mut jobs);
    Ok(Workflow {
        provider: Provider::GitHub,
        path: path.to_string(),
        name: opt(&d, ROOT, "name").unwrap_or_else(|| path.to_string()),
        triggers: triggers(&d),
        push_tags_only: push_tags_only(&d),
        env: env(&d, ROOT),
        defaults: defaults(&d, ROOT),
        jobs,
    })
}

/// A path in the checkout, `""` for the checkout itself; `None` for one
/// outside it, an expression or a glob.
fn checkout_path(p: &str) -> Option<String> {
    let p = p.trim().trim_end_matches('/');
    let p = p.strip_prefix("./").unwrap_or(p);
    let p = if p == "." { "" } else { p };
    let plain = p
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b));
    let inside = !p.starts_with('/') && !p.split('/').any(|c| c == "..");
    (plain && inside).then(|| p.to_string())
}

/// The jobs `id` needs, directly or through others.
fn needs_of(d: &Doc, entries: &[(String, usize)], id: &str) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut todo = vec![id.to_string()];
    while let Some(j) = todo.pop() {
        let Some(node) = entries.iter().find(|(k, _)| *k == j).map(|(_, n)| *n) else {
            continue;
        };
        for n in d
            .get(node, "needs")
            .map(|n| d.strings(n))
            .unwrap_or_default()
        {
            if n != id && !seen.contains(&n) && seen.len() < MAX_JOBS {
                todo.push(n.clone());
                seen.push(n);
            }
        }
    }
    seen
}

/// Gives each `actions/download-artifact` the folder it fills, when that
/// folder is the very one a job it needs uploads from: GitHub unpacks a
/// folder's contents where they are downloaded, so only then do CI's files
/// sit where vibecheck's run, one checkout with the jobs in this file's
/// order, already has them. Anything else stays untranslated, with why.
fn link_artifacts(d: &Doc, entries: &[(String, usize)], jobs: &mut [Job]) {
    let snapshot: Vec<Job> = jobs.to_vec();
    for (ix, job) in jobs.iter_mut().enumerate() {
        let ups = needs_of(d, entries, &job.id);
        for s in job.steps.iter_mut().filter(|s| {
            s.uses
                .as_deref()
                .is_some_and(|u| u.starts_with("actions/download-artifact@"))
        }) {
            let with = |k: &str| s.with.iter().find(|(x, _)| x == k).map(|(_, v)| v.clone());
            let name = with("name").unwrap_or_default();
            let at = checkout_path(&with("path").unwrap_or_default());
            let upload = snapshot.iter().enumerate().find_map(|(pix, p)| {
                let u = p.steps.iter().find(|u| {
                    u.uses
                        .as_deref()
                        .is_some_and(|x| x.starts_with("actions/upload-artifact@"))
                        && u.with.iter().any(|(k, v)| k == "name" && *v == name)
                })?;
                ups.contains(&p.id).then_some((pix, p, u))
            });
            let why = match (&upload, &at) {
                _ if name.is_empty() || name.contains("${{") => {
                    Some("it downloads artifacts by a name vibecheck adopt can't follow".to_string())
                }
                (None, _) => Some(format!("no job it needs uploads the artifact {name}")),
                (_, None) => Some("it downloads to a path outside the checkout".into()),
                (Some((pix, p, _)), _) if *pix > ix => Some(format!(
                    "the job {} that uploads it comes after it in the workflow, and vibecheck runs checks in that order",
                    p.id
                )),
                (Some((_, p, u)), Some(at)) => {
                    let from = u.with.iter().find(|(k, _)| k == "path").map(|(_, v)| v.as_str()).unwrap_or("");
                    match checkout_path(from).filter(|_| !from.contains('\n')) {
                        Some(f) if f == *at => None,
                        _ => Some(format!(
                            "the job {} uploads `{}` and it is downloaded to `{}`, so CI's files are not where vibecheck's run has them",
                            p.id,
                            from.trim(),
                            with("path").unwrap_or_else(|| ".".into())
                        )),
                    }
                }
            };
            match why {
                Some(w) => s.unread = Some(format!("it needs files another CI job made: {w}")),
                None => {
                    let dir = at.unwrap_or_default();
                    let dir = if dir.is_empty() {
                        ".".to_string()
                    } else {
                        format!("{dir}/.")
                    };
                    s.with.push(("files".into(), dir));
                }
            }
        }
    }
}

/// Reads a local action's `action.yml`.
pub fn read_action(src: &str) -> Result<Action, String> {
    let d = yaml::parse(src)?;
    let runs = d.get(ROOT, "runs").ok_or("no runs:")?;
    let inputs = d
        .get(ROOT, "inputs")
        .map(|i| {
            d.map(i)
                .iter()
                .map(|(k, v)| (k.clone(), d.get_str(*v, "default").map(str::to_string)))
                .collect()
        })
        .unwrap_or_default();
    Ok(Action {
        using: opt(&d, runs, "using").unwrap_or_default(),
        inputs,
        steps: steps(&d, runs)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_jobs_steps_and_matrix() {
        let src = "on: [push, pull_request]\nenv:\n  A: a\njobs:\n  t:\n    name: Test\n\
                   \x20   runs-on: ubuntu-latest\n    strategy:\n      matrix:\n        node: [20, 22]\n\
                   \x20   services:\n      db:\n        image: postgres\n    steps:\n\
                   \x20     - uses: actions/checkout@v4\n      - run: npm test\n        working-directory: web\n";
        let w = read(".github/workflows/ci.yml", src).unwrap();
        assert_eq!(w.triggers, ["push", "pull_request"]);
        let j = &w.jobs[0];
        assert_eq!(j.display(), "Test");
        assert_eq!(
            j.matrix,
            [("node".to_string(), vec!["20".into(), "22".into()])]
        );
        assert_eq!(j.services, ["db"]);
        assert_eq!(j.steps[0].display(), "Run actions/checkout@v4");
        assert_eq!(j.steps[1].display(), "Run npm test");
        assert_eq!(j.steps[1].working_directory.as_deref(), Some("web"));
    }
}
