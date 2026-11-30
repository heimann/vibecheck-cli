//! Pushing each run's whole bundle, logs included, to a hidden ref in the
//! repo, so a run can be checked after the machine that ran it is gone.

use std::path::Path;

use crate::bundle::Attestation;
use crate::config::RunsTarget;
use crate::flow::{internal, Stop};
use crate::limits::{MAX_LOG_READ_BYTES, PUBLISH_TIMEOUT_SECS};
use crate::traits::{RunRequest, World};

/// Refs under here are not fetched by a normal clone or fetch, which only
/// take `refs/heads/*` and `refs/tags/*`.
pub const RESULTS_REF_PREFIX: &str = "refs/vibecheck/results";
/// A value this short is too common to tell a leak from a coincidence.
const MIN_SECRET_LEN: usize = 12;
const PUBLISH_LOG_BYTES: u64 = 1024 * 1024;

/// Commits the bundle directory as it is on disk, with a private index so the
/// checkout and its index are never touched, and pushes it to a ref of its
/// own. Each run gets a new ref, so pushes never conflict.
const PUSH_SCRIPT: &str = r#"set -eu
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE
export GIT_TERMINAL_PROMPT=0
g() { git -c core.hooksPath=/dev/null -c core.excludesFile=/dev/null "$@"; }
index=$(mktemp)
trap 'rm -f "$index"' EXIT
rm -f "$index"
GIT_INDEX_FILE=$index GIT_WORK_TREE=$VIBECHECK_BUNDLE_DIR g add -A -f -- .
tree=$(GIT_INDEX_FILE=$index g write-tree)
commit=$(g -c user.name=vibecheck -c user.email=vibecheck@localhost commit-tree "$tree" -m "$VIBECHECK_REF")
g push --quiet "$VIBECHECK_REMOTE" "$commit:$VIBECHECK_REF"
echo "pushed $commit"
"#;

/// The ref one run's results go to: by head commit, then by run.
pub fn results_ref(head: &str, suffix: &str) -> String {
    format!("{RESULTS_REF_PREFIX}/{head}/{suffix}")
}

/// Refuses to push logs in which the value of a variable the checks were not
/// given shows up: something read it some other way, and the logs would carry
/// it to everyone who can read the repo. The bundle itself is not scanned:
/// its fields are vibecheck's own, and the session id is recorded on purpose.
/// Saved logins' tokens (`vibecheck login`) are watched the same way. Returns
/// the variable names, or which server's saved login, never the values.
pub fn leaked_variables(w: &World, bundle: &Attestation, dir: &Path) -> Result<Vec<String>, Stop> {
    let passed = &bundle.environment.env_passed;
    let mut watched: Vec<(String, String)> = w
        .proc
        .env_vars()
        .into_iter()
        .filter(|(k, v)| !passed.contains(k) && v.len() >= MIN_SECRET_LEN && !v.starts_with('/'))
        .collect();
    for (url, saved) in crate::flow::login::load(w)? {
        watched.push((format!("the saved login for {url}"), saved.token));
    }
    if let Some(key) = crate::flow::login::session_key_text(w)? {
        watched.push(("the session key from `vibecheck login`".into(), key));
    }
    let files = bundle
        .all_steps()
        .into_iter()
        .map(|step| dir.join(&step.log_path));
    let mut leaked = Vec::new();
    for file in files {
        let log = w.fs.read(&file, MAX_LOG_READ_BYTES).map_err(internal)?;
        for (name, value) in &watched {
            let found = log.windows(value.len()).any(|win| win == value.as_bytes());
            if found && !leaked.contains(name) {
                leaked.push(name.clone());
            }
        }
    }
    Ok(leaked)
}

/// Pushes the bundle directory `dir` to its results ref. Returns the ref.
pub fn publish(
    w: &World,
    repo: &Path,
    target: &RunsTarget,
    bundle: &Attestation,
    dir: &Path,
    suffix: &str,
) -> Result<String, Stop> {
    let leaked = leaked_variables(w, bundle, dir)?;
    if !leaked.is_empty() {
        return Err(Stop::Internal(format!(
            "not pushed: the logs contain the value of {}, which the checks were not given",
            leaked.join(", ")
        )));
    }
    let name = results_ref(&bundle.subject.head_commit, suffix);
    let log = repo
        .join(".vibecheck")
        .join(format!("results-{suffix}.log"));
    let request = RunRequest {
        command: PUSH_SCRIPT.into(),
        cwd: repo.to_path_buf(),
        env: vec![
            ("VIBECHECK_REMOTE".into(), target.remote.clone()),
            ("VIBECHECK_REF".into(), name.clone()),
            (
                "VIBECHECK_BUNDLE_DIR".into(),
                dir.to_string_lossy().into_owned(),
            ),
        ],
        inherit_env: true,
        log_path: log.clone(),
        timeout_ms: PUBLISH_TIMEOUT_SECS * 1000,
        log_limit_bytes: PUBLISH_LOG_BYTES,
    };
    let outcome = w.proc.run(&request).map_err(internal)?;
    let pushed = outcome.exit_code == Some(0) && !outcome.timed_out && !outcome.log_limit_exceeded;
    if !pushed {
        return Err(Stop::Internal(format!(
            "pushing to {} {name} failed; see {}",
            target.remote,
            log.display()
        )));
    }
    if let Err(e) = w.fs.remove_file(&log) {
        w.proc.stderr_line(&format!(
            "vibecheck: warning: could not remove {}: {e}",
            log.display()
        ));
    }
    Ok(format!("{} {name}", target.remote))
}
