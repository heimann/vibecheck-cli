//! The run log, `.vibecheck/runs.jsonl`, and publishing it to a git branch so
//! the trial can count runs from machines that no longer exist.

use std::path::{Path, PathBuf};

use serde_json::json;

use crate::bundle::Attestation;
use crate::config::RunsTarget;
use crate::flow::{internal, random_suffix, Stop};
use crate::limits::{MAX_RUNS_LOG_BYTES, MAX_RUNS_LOG_LINE_BYTES, PUBLISH_TIMEOUT_SECS};
use crate::traits::{RunRequest, World};

pub const RUNS_FILE: &str = "runs.jsonl";
const CHECKOUT_ID_FILE: &str = "checkout-id";
const CHECKOUT_ID_LEN: usize = 16;
/// The bound on what the publish script may print.
const PUBLISH_LOG_BYTES: u64 = 1024 * 1024;

/// Writes the run log's file as `runs/<checkout id>.jsonl` on the branch,
/// using only git plumbing and a private index, so the checkout, its index
/// and its branches are never touched. The branch only ever gains commits:
/// a rejected push (another checkout published first) is retried on top of
/// the new tip, and each checkout writes only its own file.
const PUBLISH_SCRIPT: &str = r#"set -eu
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_COMMON_DIR GIT_NAMESPACE
export GIT_TERMINAL_PROMPT=0
g() { git -c core.hooksPath=/dev/null "$@"; }
index=$(mktemp)
trap 'rm -f "$index"' EXIT
blob=$(g hash-object -w -- "$VIBECHECK_RUNS_FILE")
for attempt in 1 2 3; do
  found=0
  g ls-remote --exit-code "$VIBECHECK_REMOTE" "refs/heads/$VIBECHECK_BRANCH" >/dev/null || found=$?
  rm -f "$index"
  if [ "$found" -eq 0 ]; then
    g fetch --quiet --no-tags --no-write-fetch-head "$VIBECHECK_REMOTE" "+refs/heads/$VIBECHECK_BRANCH:refs/vibecheck/runs"
    parent=$(g rev-parse --verify --quiet "refs/vibecheck/runs^{commit}")
    GIT_INDEX_FILE=$index g read-tree "$parent"
  elif [ "$found" -eq 2 ]; then
    parent=
    GIT_INDEX_FILE=$index g read-tree --empty
  else
    echo "cannot reach $VIBECHECK_REMOTE" >&2
    exit 1
  fi
  GIT_INDEX_FILE=$index g update-index --add --cacheinfo "100644,$blob,$VIBECHECK_RUNS_PATH"
  tree=$(GIT_INDEX_FILE=$index g write-tree)
  if [ -n "$parent" ] && [ "$tree" = "$(g rev-parse "$parent^{tree}")" ]; then
    echo "already published"
    exit 0
  fi
  if [ -n "$parent" ]; then set -- -p "$parent"; else set --; fi
  commit=$(g -c user.name=vibecheck -c user.email=vibecheck@localhost commit-tree "$tree" "$@" -m "$VIBECHECK_RUNS_PATH")
  if g push --quiet "$VIBECHECK_REMOTE" "$commit:refs/heads/$VIBECHECK_BRANCH"; then
    echo "published $commit (attempt $attempt)"
    exit 0
  fi
done
echo "push rejected 3 times" >&2
exit 1
"#;

/// One line per finished run, for the trial numbers. It records what each
/// step did, as in the bundle, so a run can be counted without its bundle.
pub fn append(
    w: &World,
    repo: &Path,
    bundle: &Attestation,
    duration_ms: u64,
    out: &Path,
) -> Result<(), Stop> {
    let dir = repo.join(".vibecheck");
    w.fs.create_dir_all(&dir).map_err(internal)?;
    let steps: Vec<_> = bundle
        .all_steps()
        .into_iter()
        .map(|s| {
            json!({
                "id": s.id,
                "required": s.required,
                "exit_code": s.exit_code,
                "signal": s.signal,
                "timed_out": s.timed_out,
                "log_limit_exceeded": s.log_limit_exceeded,
                "duration_ms": s.duration_ms,
            })
        })
        .collect();
    let line = json!({
        "repo": bundle.subject.repo,
        "head_commit": bundle.subject.head_commit,
        "tree_hash": bundle.subject.tree_hash,
        "base_commit": bundle.subject.base_commit,
        "result": bundle.result.as_str(),
        "dirty": bundle.environment.dirty,
        "clean_worktree": bundle.environment.clean_worktree,
        "config_sha256": bundle.environment.config_sha256,
        "config_changed": bundle.change.config_changed,
        "vibecheck_version": bundle.environment.vibecheck_version,
        "platform": bundle.environment.platform,
        "duration_ms": duration_ms,
        "started_at": bundle.started_at,
        "finished_at": bundle.finished_at,
        "session": bundle.agent.session,
        "steps": steps,
        "evidence": bundle.claims.as_ref().and_then(|p| p.evidence),
        "bundle": out.to_string_lossy(),
    })
    .to_string();
    if line.len() > MAX_RUNS_LOG_LINE_BYTES {
        return Err(Stop::Internal("run log line is too long".into()));
    }
    w.fs.append_line(&dir.join(RUNS_FILE), &line)
        .map_err(internal)
}

/// Publishes this checkout's whole run log, so a run whose publish failed is
/// carried by the next one that succeeds. Returns where it was published.
pub fn publish(w: &World, repo: &Path, target: &RunsTarget, suffix: &str) -> Result<String, Stop> {
    let dir = repo.join(".vibecheck");
    let file = dir.join(RUNS_FILE);
    let size =
        w.fs.read(&file, MAX_RUNS_LOG_BYTES)
            .map_err(internal)?
            .len();
    assert!(size as u64 <= MAX_RUNS_LOG_BYTES);
    let path = format!("runs/{}.jsonl", checkout_id(w, &dir)?);
    let log = dir.join(format!("publish-{suffix}.log"));
    let request = RunRequest {
        command: PUBLISH_SCRIPT.into(),
        cwd: repo.to_path_buf(),
        env: vec![
            ("VIBECHECK_REMOTE".into(), target.remote.clone()),
            ("VIBECHECK_BRANCH".into(), target.branch.clone()),
            ("VIBECHECK_RUNS_PATH".into(), path.clone()),
            (
                "VIBECHECK_RUNS_FILE".into(),
                file.to_string_lossy().into_owned(),
            ),
        ],
        inherit_env: true,
        log_path: log.clone(),
        timeout_ms: PUBLISH_TIMEOUT_SECS * 1000,
        log_limit_bytes: PUBLISH_LOG_BYTES,
    };
    let outcome = w.proc.run(&request).map_err(internal)?;
    let published =
        outcome.exit_code == Some(0) && !outcome.timed_out && !outcome.log_limit_exceeded;
    if !published {
        return Err(Stop::Internal(format!(
            "publishing to {} {} failed; see {}",
            target.remote,
            target.branch,
            log.display()
        )));
    }
    if let Err(e) = w.fs.remove_file(&log) {
        w.proc.stderr_line(&format!(
            "vibecheck: warning: could not remove {}: {e}",
            log.display()
        ));
    }
    Ok(format!("{} {}:{path}", target.remote, target.branch))
}

/// A random id per checkout, kept in `.vibecheck/`, so each checkout writes
/// only its own file on the branch.
fn checkout_id(w: &World, dir: &Path) -> Result<String, Stop> {
    let file: PathBuf = dir.join(CHECKOUT_ID_FILE);
    if w.fs.exists(&file).map_err(internal)? {
        let bytes = w.fs.read(&file, 64).map_err(internal)?;
        let id = String::from_utf8(bytes).unwrap_or_default();
        let id = id.trim_end();
        if id.len() == CHECKOUT_ID_LEN && id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(id.to_string());
        }
        return Err(Stop::Internal(format!(
            "{} is not a checkout id",
            file.display()
        )));
    }
    let id = random_suffix(w)?;
    assert!(id.len() == CHECKOUT_ID_LEN);
    w.fs.write_atomic(&file, format!("{id}\n").as_bytes(), false)
        .map_err(internal)?;
    Ok(id)
}
