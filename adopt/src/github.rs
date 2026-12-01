//! What GitHub's Actions API says about CI runs, read from its JSON, and
//! the run and job shapes GitLab's and CircleCI's results are read into
//! (`ci_results`).

use serde_json::Value;

/// Which CI a run's results come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Forge {
    GitHub,
    GitLab,
    CircleCi,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiRun {
    pub forge: Forge,
    /// Newer runs have larger ids.
    pub id: u64,
    /// What its CI calls the run when asked for its jobs: GitHub's run id,
    /// GitLab's pipeline id, CircleCI's workflow id.
    pub key: String,
    /// The workflow's name; CircleCI runs several from one file.
    pub name: String,
    /// Such as `.github/workflows/ci.yml`.
    pub workflow_path: String,
    pub event: String,
    pub head_sha: String,
    /// `None` while it runs.
    pub conclusion: Option<String>,
    pub attempt: u64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiJob {
    pub name: String,
    pub conclusion: Option<String>,
    pub url: String,
    pub steps: Vec<CiStepResult>,
    /// Lines of the job's log that say something failed, read only for a
    /// job that failed at a step running a check beside setup.
    pub failed_lines: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CiStepResult {
    pub number: usize,
    pub name: String,
    pub conclusion: Option<String>,
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

fn parse(bytes: &[u8]) -> Result<Value, String> {
    serde_json::from_slice(bytes).map_err(|e| format!("GitHub's answer is not JSON: {e}"))
}

/// `GET /repos/{repo}/actions/runs`.
pub fn runs(bytes: &[u8]) -> Result<Vec<CiRun>, String> {
    let v = parse(bytes)?;
    let list = v["workflow_runs"]
        .as_array()
        .ok_or("GitHub's answer has no workflow_runs")?;
    let mut out = Vec::with_capacity(list.len());
    for r in list {
        let sha = s(r, "head_sha");
        if !vibecheck_core::digest::is_git_oid(&sha) {
            return Err(format!("a run with head_sha {sha:?}"));
        }
        let path = s(r, "path");
        let id = r["id"].as_u64().ok_or("a run without an id")?;
        out.push(CiRun {
            forge: Forge::GitHub,
            id,
            key: id.to_string(),
            name: s(r, "name"),
            workflow_path: path.split('@').next().unwrap_or(&path).to_string(),
            event: s(r, "event"),
            head_sha: sha,
            conclusion: r["conclusion"].as_str().map(str::to_string),
            attempt: r["run_attempt"].as_u64().unwrap_or(1),
            url: s(r, "html_url"),
        });
    }
    Ok(out)
}

/// `GET /repos/{repo}/actions/runs/{id}/jobs`.
pub fn jobs(bytes: &[u8]) -> Result<Vec<CiJob>, String> {
    let v = parse(bytes)?;
    let list = v["jobs"].as_array().ok_or("GitHub's answer has no jobs")?;
    Ok(list
        .iter()
        .map(|j| CiJob {
            name: s(j, "name"),
            conclusion: j["conclusion"].as_str().map(str::to_string),
            url: s(j, "html_url"),
            steps: j["steps"]
                .as_array()
                .map(|steps| {
                    steps
                        .iter()
                        .map(|st| CiStepResult {
                            number: st["number"].as_u64().unwrap_or(0) as usize,
                            name: s(st, "name"),
                            conclusion: st["conclusion"].as_str().map(str::to_string),
                        })
                        .collect()
                })
                .unwrap_or_default(),
            failed_lines: Vec::new(),
        })
        .collect())
}

/// `owner/name` from a github.com remote URL.
pub fn slug(remote: &str) -> Option<String> {
    let rest = remote
        .strip_prefix("https://github.com/")
        .or_else(|| remote.strip_prefix("git@github.com:"))
        .or_else(|| remote.strip_prefix("ssh://git@github.com/"))
        .or_else(|| remote.strip_prefix("http://github.com/"))?;
    let rest = rest.trim_end_matches('/').trim_end_matches(".git");
    let mut parts = rest.split('/');
    let (o, n) = (parts.next()?, parts.next()?);
    let ok = |p: &str| {
        !p.is_empty()
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    (parts.next().is_none() && ok(o) && ok(n)).then(|| format!("{o}/{n}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_runs_jobs_and_slugs() {
        let r = runs(br#"{"workflow_runs":[{"id":7,"path":".github/workflows/ci.yml@refs/heads/main","event":"push","head_sha":"0123456789abcdef0123456789abcdef01234567","conclusion":"failure","run_attempt":2,"html_url":"u"}]}"#).unwrap();
        assert_eq!(r[0].workflow_path, ".github/workflows/ci.yml");
        assert_eq!(r[0].attempt, 2);
        let j = jobs(br#"{"jobs":[{"name":"Test","conclusion":"success","html_url":"j","steps":[{"number":2,"name":"Run x","conclusion":"success"}]}]}"#).unwrap();
        assert_eq!(j[0].steps[0].number, 2);
        assert_eq!(
            slug("https://github.com/example/links.git").as_deref(),
            Some("example/links")
        );
        assert_eq!(slug("git@github.com:a/b").as_deref(), Some("a/b"));
        assert_eq!(slug("https://gitlab.com/a/b"), None);
        assert_eq!(slug("https://github.com/a/b/c"), None);
    }
}
