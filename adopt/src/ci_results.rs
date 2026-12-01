//! Past CI results, read from GitHub Actions (through `gh`), and from
//! GitLab CI and CircleCI through their public APIs with no token, into the
//! same runs and jobs, so every provider's jobs are compared alike.
//!
//! GitLab and CircleCI do not number their steps as GitHub does. A failed
//! GitLab job is named by the last command its log shows it starting (it
//! stops at the first that fails); a failed CircleCI job by the step its
//! API says failed. `compare` matches that name to the job's own steps.

use serde_json::Value;

use crate::github::{self, CiJob, CiRun, CiStepResult, Forge};
use crate::limits::{MAX_CI_LOG_BYTES, MAX_GITHUB_BYTES};
use crate::traits::Host;

/// The GitLab pipeline sources that check changes: pushes, and merge
/// request and merge train pipelines.
const GITLAB_SOURCES: [&str; 2] = ["push", "merge_request_event"];

/// Where one CI's results are read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// `owner/name` on github.com.
    GitHub(String),
    /// A GitLab host, such as `gitlab.com`, and the project's full path.
    GitLab { host: String, project: String },
    /// CircleCI's name for the repo's host (`github` or `bitbucket`), the
    /// repo's `owner/name`, and the config file the runs come from.
    CircleCi {
        vcs: String,
        slug: String,
        file: String,
    },
}

/// The host and path of a remote URL, such as `gitlab.com` and
/// `gitlab-org/cli` for `https://gitlab.com/gitlab-org/cli.git`.
pub fn host_and_path(remote: &str) -> Option<(String, String)> {
    let rest = remote
        .strip_prefix("https://")
        .or_else(|| remote.strip_prefix("http://"))
        .or_else(|| remote.strip_prefix("ssh://git@"))
        .or_else(|| remote.strip_prefix("git@"))?;
    let (host, path) = rest.split_once(['/', ':'])?;
    let host = host.rsplit('@').next()?.to_ascii_lowercase();
    let path = path.trim_end_matches('/').trim_end_matches(".git");
    let plain = |p: &str| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    let parts: Vec<&str> = path.split('/').collect();
    let ok = parts.len() >= 2
        && parts.iter().all(|p| plain(p) && *p != "." && *p != "..")
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'));
    ok.then(|| (host, path.to_string()))
}

fn enc(s: &str) -> String {
    s.replace('/', "%2F")
}

fn json(bytes: &[u8], who: &str) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("{who}'s answer is not JSON: {e}"))
}

fn sha_of(v: &Value, key: &str) -> Result<String, String> {
    let sha = v[key].as_str().unwrap_or("").to_string();
    if vibecheck_core::digest::is_git_oid(&sha) {
        Ok(sha)
    } else {
        Err(format!("a run with {key} {sha:?}"))
    }
}

impl Source {
    pub fn forge(&self) -> Forge {
        match self {
            Source::GitHub(_) => Forge::GitHub,
            Source::GitLab { .. } => Forge::GitLab,
            Source::CircleCi { .. } => Forge::CircleCi,
        }
    }

    /// Where the results were read, for the report.
    pub fn label(&self) -> String {
        match self {
            Source::GitHub(slug) => format!("github.com/{slug}"),
            Source::GitLab { host, project } => format!("{host}/{project}"),
            Source::CircleCi { vcs, slug, .. } => format!("CircleCI ({vcs}/{slug})"),
        }
    }

    fn get(&self, host: &dyn Host, url: &str) -> Result<Vec<u8>, String> {
        match self {
            Source::GitHub(_) => {
                let b = host.github(url)?;
                if b.len() as u64 > MAX_GITHUB_BYTES {
                    return Err(format!(
                        "GitHub's answer to {url} is larger than {MAX_GITHUB_BYTES} bytes"
                    ));
                }
                Ok(b)
            }
            _ => host.http_get(url, MAX_GITHUB_BYTES),
        }
    }

    fn gitlab_api(host: &str, project: &str, rest: &str) -> String {
        format!("https://{host}/api/v4/projects/{}/{rest}", enc(project))
    }

    fn circle_v1(vcs: &str, slug: &str, rest: &str) -> String {
        format!("https://circleci.com/api/v1.1/project/{vcs}/{slug}{rest}")
    }

    /// Finished runs that tested a commit's own code, newest first, then
    /// CI's older failures, which are the rarer evidence; at most `limit`
    /// of each.
    pub fn recent(&self, host: &dyn Host, limit: usize) -> Result<Vec<CiRun>, String> {
        let (mut recent, mut failures) = self.fetch(host, limit)?;
        let mut out: Vec<CiRun> = Vec::new();
        for list in [&mut recent, &mut failures] {
            list.sort_by_key(|r| std::cmp::Reverse(r.id));
            let room = out.len() + limit;
            for r in list.drain(..) {
                if out.len() == room {
                    break;
                }
                if !out.iter().any(|o| same_run(o, &r)) {
                    out.push(r);
                }
            }
        }
        Ok(out)
    }

    /// Recent finished runs, and recent failures, as each CI lists them.
    fn fetch(&self, host: &dyn Host, limit: usize) -> Result<(Vec<CiRun>, Vec<CiRun>), String> {
        let mut recent = Vec::new();
        let mut failures = Vec::new();
        match self {
            Source::GitHub(slug) => {
                for event in ["push", "merge_group"] {
                    let mut page = 1;
                    let mut got = 0;
                    while got < limit {
                        let path = format!(
                            "repos/{slug}/actions/runs?event={event}&status=completed&per_page=100&page={page}"
                        );
                        let runs = github::runs(&self.get(host, &path)?)?;
                        if runs.is_empty() {
                            break;
                        }
                        got += runs.len();
                        recent.extend(runs);
                        page += 1;
                    }
                    let path = format!(
                        "repos/{slug}/actions/runs?event={event}&status=failure&per_page=100&page=1"
                    );
                    failures.extend(github::runs(&self.get(host, &path)?)?);
                }
            }
            Source::GitLab { host: h, project } => {
                self.gitlab_lists(host, (h, project), limit, (&mut recent, &mut failures))?;
            }
            Source::CircleCi { vcs, slug, file } => {
                // CircleCI builds a branch's own commit, pull request or not.
                for page in 0..limit.div_ceil(100) {
                    let url = Self::circle_v1(
                        vcs,
                        slug,
                        &format!("?limit=100&offset={}&shallow=true", page * 100),
                    );
                    let bytes = self.get(host, &url)?;
                    let got = circle_workflows(&bytes, file)?;
                    let empty = json(&bytes, "CircleCI")?
                        .as_array()
                        .is_none_or(Vec::is_empty);
                    recent.extend(got);
                    if empty {
                        break;
                    }
                }
                let url = Self::circle_v1(vcs, slug, "?limit=100&filter=failed&shallow=true");
                failures.extend(circle_workflows(&self.get(host, &url)?, file)?);
            }
        }
        Ok((recent, failures))
    }

    /// GitLab's push, merge request and merge train pipelines.
    fn gitlab_lists(
        &self,
        host: &dyn Host,
        (h, project): (&str, &str),
        limit: usize,
        (recent, failures): (&mut Vec<CiRun>, &mut Vec<CiRun>),
    ) -> Result<(), String> {
        // A pipeline's sha is the code it tested, even a merge GitLab
        // made, and a replay fetches and runs that same commit.
        for source in GITLAB_SOURCES {
            for page in 1..=limit.div_ceil(100) {
                let url = Self::gitlab_api(
                    h,
                    project,
                    &format!("pipelines?source={source}&scope=finished&per_page=100&page={page}"),
                );
                let runs = gitlab_pipelines(&self.get(host, &url)?)?;
                if runs.is_empty() {
                    break;
                }
                recent.extend(runs);
            }
            let url = Self::gitlab_api(
                h,
                project,
                &format!("pipelines?source={source}&status=failed&per_page=100&page=1"),
            );
            failures.extend(gitlab_pipelines(&self.get(host, &url)?)?);
        }
        Ok(())
    }

    /// Every finished run of `sha`'s own code, so a commit replayed for one
    /// workflow's failure is compared in every workflow.
    pub fn runs_of(&self, host: &dyn Host, sha: &str) -> Result<Vec<CiRun>, String> {
        match self {
            Source::GitHub(slug) => {
                let path = format!(
                    "repos/{slug}/actions/runs?head_sha={sha}&status=completed&per_page=100"
                );
                Ok(github::runs(&self.get(host, &path)?)?
                    .into_iter()
                    .filter(|r| r.event == "push" || r.event == "merge_group")
                    .collect())
            }
            Source::GitLab { host: h, project } => {
                let url = Self::gitlab_api(
                    h,
                    project,
                    &format!("pipelines?sha={sha}&scope=finished&per_page=100"),
                );
                // Only the pipelines that check changes, as in the lists
                // read: another source on the same commit, such as an AI
                // agent's run, is not CI's verdict on it.
                Ok(gitlab_pipelines(&self.get(host, &url)?)?
                    .into_iter()
                    .filter(|r| GITLAB_SOURCES.contains(&r.event.as_str()))
                    .collect())
            }
            // CircleCI's API cannot ask by commit; its recent list has them.
            Source::CircleCi { .. } => Ok(Vec::new()),
        }
    }

    /// The lines of a failed GitHub job's log that say something failed,
    /// lower-cased; empty for other CIs or when the log can't be read.
    pub fn failed_lines(&self, host: &dyn Host, job: &CiJob) -> Vec<String> {
        let Source::GitHub(slug) = self else {
            return Vec::new();
        };
        let Some(id) = job
            .url
            .rsplit("/job/")
            .next()
            .filter(|i| i.bytes().all(|b| b.is_ascii_digit()) && !i.is_empty())
        else {
            return Vec::new();
        };
        let Ok(log) = host.github(&format!("repos/{slug}/actions/jobs/{id}/logs")) else {
            return Vec::new();
        };
        if log.len() as u64 > MAX_CI_LOG_BYTES {
            return Vec::new();
        }
        String::from_utf8_lossy(&log)
            .lines()
            .map(|l| plain(l).to_lowercase())
            .filter(|l| l.contains("fail"))
            .collect()
    }

    /// The jobs of one run, each failed one with the step it failed at
    /// when its CI says.
    pub fn jobs(&self, host: &dyn Host, run: &CiRun) -> Result<Vec<CiJob>, String> {
        match self {
            Source::GitHub(slug) => {
                let path = format!("repos/{slug}/actions/runs/{}/jobs?per_page=100", run.key);
                github::jobs(&self.get(host, &path)?)
            }
            Source::GitLab { host: h, project } => {
                let url = Self::gitlab_api(
                    h,
                    project,
                    &format!("pipelines/{}/jobs?per_page=100", run.key),
                );
                let mut jobs = gitlab_jobs(&self.get(host, &url)?)?;
                for j in jobs
                    .iter_mut()
                    .filter(|j| j.conclusion.as_deref() == Some("failure"))
                {
                    // The job's raw log, which a public project shows anyone.
                    let log = host
                        .http_get(&format!("{}/raw", j.url), MAX_CI_LOG_BYTES)
                        .ok()
                        .map(|b| String::from_utf8_lossy(&b).into_owned());
                    if let Some(cmd) = log.as_deref().and_then(gitlab_failed_command) {
                        j.steps.push(CiStepResult {
                            number: 0,
                            name: cmd,
                            conclusion: Some("failure".into()),
                        });
                    }
                }
                Ok(jobs)
            }
            Source::CircleCi { vcs, slug, .. } => {
                let url = format!("https://circleci.com/api/v2/workflow/{}/job", run.key);
                let mut jobs = circle_jobs(&self.get(host, &url)?, vcs, slug)?;
                for j in jobs
                    .iter_mut()
                    .filter(|j| j.conclusion.as_deref() == Some("failure"))
                {
                    let num = j.url.rsplit('/').next().unwrap_or("").to_string();
                    let detail = self.get(host, &Self::circle_v1(vcs, slug, &format!("/{num}")));
                    if let Some(step) = detail.ok().and_then(|b| circle_failed_step(&b)) {
                        j.steps.push(CiStepResult {
                            number: 0,
                            name: step,
                            conclusion: Some("failure".into()),
                        });
                    }
                }
                Ok(jobs)
            }
        }
    }
}

/// One run per commit, file and workflow: the newest.
pub fn same_run(a: &CiRun, b: &CiRun) -> bool {
    a.head_sha == b.head_sha && a.workflow_path == b.workflow_path && a.name == b.name
}

/// `GET /projects/:id/pipelines`.
pub fn gitlab_pipelines(bytes: &[u8]) -> Result<Vec<CiRun>, String> {
    let v = json(bytes, "GitLab")?;
    let list = v
        .as_array()
        .ok_or("GitLab's answer is not a list of pipelines")?;
    let mut out = Vec::with_capacity(list.len());
    for p in list {
        let id = p["id"].as_u64().ok_or("a pipeline without an id")?;
        let conclusion = match p["status"].as_str().unwrap_or("") {
            "success" => Some("success"),
            "failed" => Some("failure"),
            "canceled" => Some("cancelled"),
            "skipped" => Some("skipped"),
            _ => None,
        };
        out.push(CiRun {
            forge: Forge::GitLab,
            id,
            key: id.to_string(),
            name: String::new(),
            workflow_path: crate::other_ci::GITLAB_FILE.into(),
            event: p["source"].as_str().unwrap_or("push").to_string(),
            head_sha: sha_of(p, "sha")?,
            conclusion: conclusion.map(str::to_string),
            attempt: 1,
            url: p["web_url"].as_str().unwrap_or("").to_string(),
        });
    }
    Ok(out)
}

/// `GET /projects/:id/pipelines/:id/jobs`: the latest try of each job.
pub fn gitlab_jobs(bytes: &[u8]) -> Result<Vec<CiJob>, String> {
    let v = json(bytes, "GitLab")?;
    let list = v
        .as_array()
        .ok_or("GitLab's answer is not a list of jobs")?;
    Ok(list
        .iter()
        .map(|j| {
            let reason = j["failure_reason"].as_str().unwrap_or("");
            let conclusion = match j["status"].as_str().unwrap_or("") {
                "success" => "success".to_string(),
                // Only a script that failed is a result of the code.
                "failed" if reason == "script_failure" => "failure".to_string(),
                "failed" => format!("failed on GitLab's side ({reason})"),
                "canceled" => "cancelled".to_string(),
                other => other.to_string(),
            };
            CiJob {
                name: j["name"].as_str().unwrap_or("").to_string(),
                conclusion: Some(conclusion),
                url: j["web_url"].as_str().unwrap_or("").to_string(),
                steps: Vec::new(),
                failed_lines: Vec::new(),
            }
        })
        .collect())
}

/// Removes terminal colour codes and GitLab's `\x1b[0K` line clears.
pub fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            for d in chars.by_ref() {
                if d.is_ascii_alphabetic() {
                    break;
                }
            }
        } else if c != '\r' {
            out.push(c);
        }
    }
    out
}

/// The command a failed GitLab job stopped at: the last one its log shows
/// starting (`$ command`) in the job's script section, which holds
/// before_script and script, and stops at the first command that fails.
/// `None` when the log has no such section or the job did not fail there.
pub fn gitlab_failed_command(log: &str) -> Option<String> {
    let mut in_script = false;
    let mut last = None;
    let mut ended = false;
    for raw in log.lines() {
        let line = plain(raw);
        // Newer runners put a time and a stream tag before each line.
        let text = match line.split_once(' ') {
            Some((t, rest)) if t.ends_with('Z') && t.contains('T') => rest
                .split_once(' ')
                .filter(|(tag, _)| tag.len() == 3 || tag.len() == 4)
                .map_or(rest, |(_, r)| r),
            _ => line.as_str(),
        };
        if text.contains(":step_script") {
            if text.contains("section_start:") {
                in_script = true;
            } else if text.contains("section_end:") {
                in_script = false;
                ended = true;
            }
            continue;
        }
        if in_script {
            if let Some(cmd) = text.strip_prefix("$ ") {
                let cmd = cmd
                    .trim_end_matches("# collapsed multi-line command")
                    .trim();
                last = Some(cmd.to_string());
            }
        }
    }
    let failed = log.contains("ERROR: Job failed: exit code");
    last.filter(|_| ended && failed)
}

/// `GET /api/v1.1/project/:vcs/:slug`: builds, grouped into one run per
/// CircleCI workflow, named by the workflow. A run's id is its newest
/// build number, and it failed when any build of it did.
pub fn circle_workflows(bytes: &[u8], file: &str) -> Result<Vec<CiRun>, String> {
    let v = json(bytes, "CircleCI")?;
    let list = v
        .as_array()
        .ok_or("CircleCI's answer is not a list of builds")?;
    let mut out: Vec<CiRun> = Vec::new();
    for b in list {
        let Some(wf) = b["workflows"]["workflow_id"].as_str() else {
            continue;
        };
        let num = b["build_num"].as_u64().ok_or("a build without a number")?;
        let status = b["status"].as_str().unwrap_or("");
        let said = match status {
            "success" | "fixed" | "no_tests" => Some("success"),
            "failed" | "timedout" | "infrastructure_fail" => Some("failure"),
            "canceled" => Some("cancelled"),
            "not_run" => Some("skipped"),
            _ => None,
        };
        if let Some(r) = out.iter_mut().find(|r| r.key == wf) {
            r.id = r.id.max(num);
            r.conclusion = match (r.conclusion.as_deref(), said) {
                (_, None) | (None, _) => None,
                (Some("failure"), _) | (_, Some("failure")) => Some("failure".into()),
                (Some("cancelled"), _) | (_, Some("cancelled")) => Some("cancelled".into()),
                (Some(x), _) => Some(x.to_string()),
            };
            continue;
        }
        out.push(CiRun {
            forge: Forge::CircleCi,
            id: num,
            key: wf.to_string(),
            name: b["workflows"]["workflow_name"]
                .as_str()
                .unwrap_or("")
                .to_string(),
            workflow_path: file.to_string(),
            event: "push".into(),
            head_sha: sha_of(b, "vcs_revision")?,
            conclusion: said.map(str::to_string),
            attempt: 1,
            url: format!("https://app.circleci.com/pipelines/workflows/{wf}"),
        });
    }
    Ok(out)
}

/// `GET /api/v2/workflow/:id/job`.
pub fn circle_jobs(bytes: &[u8], vcs: &str, slug: &str) -> Result<Vec<CiJob>, String> {
    let v = json(bytes, "CircleCI")?;
    let list = v["items"]
        .as_array()
        .ok_or("CircleCI's answer has no items")?;
    let short = if vcs == "bitbucket" { "bb" } else { "gh" };
    Ok(list
        .iter()
        .filter(|j| j["type"].as_str() != Some("approval"))
        .map(|j| {
            let conclusion = match j["status"].as_str().unwrap_or("") {
                "success" => "success".to_string(),
                "failed" => "failure".to_string(),
                "canceled" => "cancelled".to_string(),
                other => other.replace('_', " "),
            };
            let num = j["job_number"]
                .as_u64()
                .map_or(String::new(), |n| n.to_string());
            CiJob {
                name: j["name"].as_str().unwrap_or("").to_string(),
                conclusion: Some(conclusion),
                url: format!("https://circleci.com/{short}/{slug}/{num}"),
                steps: Vec::new(),
                failed_lines: Vec::new(),
            }
        })
        .collect())
}

/// `GET /api/v1.1/project/:vcs/:slug/:num`: the name of the first step
/// that failed or timed out.
pub fn circle_failed_step(bytes: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    v["steps"].as_array()?.iter().find_map(|s| {
        let failed = s["actions"]
            .as_array()?
            .iter()
            .any(|a| matches!(a["status"].as_str(), Some("failed" | "timedout")));
        failed.then(|| s["name"].as_str().unwrap_or("").to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

    #[test]
    fn remotes_name_their_host_and_project() {
        assert_eq!(
            host_and_path("https://gitlab.com/gitlab-org/cli.git"),
            Some(("gitlab.com".into(), "gitlab-org/cli".into()))
        );
        assert_eq!(
            host_and_path("git@gitlab.example.com:a/b/c.git"),
            Some(("gitlab.example.com".into(), "a/b/c".into()))
        );
        assert_eq!(host_and_path("https://gitlab.com/a/../b"), None);
        assert_eq!(host_and_path("/local/path"), None);
    }

    #[test]
    fn gitlab_pipelines_and_jobs() {
        let p = gitlab_pipelines(
            format!(r#"[{{"id":9,"sha":"{SHA}","status":"failed","web_url":"u"}},{{"id":8,"sha":"{SHA}","status":"running","web_url":"u"}}]"#)
                .as_bytes(),
        )
        .unwrap();
        assert_eq!(p[0].conclusion.as_deref(), Some("failure"));
        assert_eq!(p[1].conclusion, None);
        let j = gitlab_jobs(br#"[{"name":"lint","status":"failed","failure_reason":"script_failure","web_url":"w"},
            {"name":"unit","status":"failed","failure_reason":"runner_system_failure","web_url":"w"}]"#)
        .unwrap();
        assert_eq!(j[0].conclusion.as_deref(), Some("failure"));
        assert_eq!(
            j[1].conclusion.as_deref(),
            Some("failed on GitLab's side (runner_system_failure)"),
            "a runner failure is not the code's"
        );
    }

    #[test]
    fn a_gitlab_log_names_the_command_the_job_stopped_at() {
        let log = "2026-11-24T14:34:21.639464Z 00O+section_start:1795530861:step_script\r\x1b[0K\n\
                   2026-11-24T14:34:21.866575Z 01O \x1b[32;1m$ apt-get update\x1b[0;m\n\
                   2026-11-24T14:34:31.808433Z 01O \x1b[32;1m$ if true; then # collapsed multi-line command\x1b[0;m\n\
                   2026-11-24T14:34:31.813622Z 01O \x1b[32;1m$ make test\x1b[0;m\n\
                   2026-11-24T14:39:58.174542Z 01E make: *** [Makefile:67: build] Error 1\n\
                   2026-11-24T14:39:58.567928Z 00O section_end:1795531198:step_script\r\x1b[0K\n\
                   2026-11-24T14:39:58.569394Z 00O+section_start:1795531198:after_script\n\
                   2026-11-24T14:39:58.569394Z 00O $ ./cleanup.sh\n\
                   2026-11-24T14:39:59.700381Z 00O ERROR: Job failed: exit code 1\n";
        assert_eq!(gitlab_failed_command(log).as_deref(), Some("make test"));
        let old = "section_start:1:step_script\n$ go test ./...\nsection_end:2:step_script\nERROR: Job failed: exit code 2\n";
        assert_eq!(gitlab_failed_command(old).as_deref(), Some("go test ./..."));
        // Cut off before the script ended: which command failed is unknown.
        assert_eq!(
            gitlab_failed_command("section_start:1:step_script\n$ a\n"),
            None
        );
    }

    #[test]
    fn circleci_builds_group_into_workflows() {
        let b = format!(
            r#"[{{"build_num":12,"status":"success","vcs_revision":"{SHA}","workflows":{{"workflow_id":"w1","workflow_name":"ci"}}}},
                {{"build_num":11,"status":"failed","vcs_revision":"{SHA}","workflows":{{"workflow_id":"w1","workflow_name":"ci"}}}},
                {{"build_num":10,"status":"success","vcs_revision":"{SHA}","workflows":{{"workflow_id":"w2","workflow_name":"nightly"}}}}]"#
        );
        let r = circle_workflows(b.as_bytes(), ".circleci/config.yml").unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].id, r[0].conclusion.as_deref()), (12, Some("failure")));
        assert!(
            !same_run(&r[0], &r[1]),
            "two workflows of one commit are two runs"
        );
        let j = circle_jobs(
            br#"{"items":[{"name":"test","status":"failed","job_number":11,"type":"build"},{"name":"hold","status":"on_hold","type":"approval"}]}"#,
            "github",
            "o/r",
        )
        .unwrap();
        assert_eq!(j.len(), 1);
        assert_eq!(j[0].url, "https://circleci.com/gh/o/r/11");
        let s = circle_failed_step(
            br#"{"steps":[{"name":"Checkout code","actions":[{"status":"success"}]},{"name":"go test","actions":[{"status":"failed"}]}]}"#,
        );
        assert_eq!(s.as_deref(), Some("go test"));
    }
}
