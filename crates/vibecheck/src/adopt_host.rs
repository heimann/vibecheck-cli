//! The real `vibecheck_adopt::traits::Host`: GitHub through the `gh` CLI,
//! and git plumbing for replays.

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};

use vibecheck_adopt::traits::Host;
use vibecheck_core::traits::Fallible;

pub struct RealHost;

fn run(repo: &Path, args: &[&str], env: &[(&str, &str)], input: Option<&[u8]>) -> Fallible<String> {
    let mut c = Command::new("git");
    c.current_dir(repo).args(args);
    for (k, v) in env {
        c.env(k, v);
    }
    c.stdin(if input.is_some() {
        Stdio::piped()
    } else {
        Stdio::null()
    })
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("git: {e}"))?;
    if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(bytes).map_err(|e| format!("git: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

impl Host for RealHost {
    fn github(&self, path: &str) -> Fallible<Vec<u8>> {
        let mut gh = Command::new("gh");
        gh.args(["api", "-H", "Accept: application/vnd.github+json"]);
        // A CI job's log is coloured; gh prints it only when told to.
        if path.ends_with("/logs") {
            gh.arg("--allow-escape-sequences");
        }
        let out = gh
            .arg(path)
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run the GitHub CLI (gh): {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "gh api {path}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(out.stdout)
    }

    fn http_get(&self, url: &str, max: u64) -> Fallible<Vec<u8>> {
        // No credentials: only what a public project shows anyone.
        let out = Command::new("curl")
            .args([
                "-sSfL",
                "--proto",
                "=https",
                "--max-time",
                "60",
                "--max-filesize",
                &max.to_string(),
                "-H",
                "Accept: application/json",
                "--",
                url,
            ])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("cannot run curl: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "{url}: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        if out.stdout.len() as u64 > max {
            return Err(format!("{url}: larger than {max} bytes"));
        }
        Ok(out.stdout)
    }

    fn fetch_commit(&self, repo: &Path, commit: &str) -> Fallible<()> {
        run(
            repo,
            &["fetch", "-q", "--no-tags", "origin", commit],
            &[],
            None,
        )?;
        // A ref keeps it from being collected, so the replay stays checkable.
        run(
            repo,
            &[
                "update-ref",
                &format!("refs/vibecheck/adopt/{commit}"),
                commit,
            ],
            &[],
            None,
        )
        .map(|_| ())
    }

    fn commit_with_file(
        &self,
        repo: &Path,
        commit: &str,
        path: &str,
        bytes: &[u8],
    ) -> Fallible<String> {
        let blob = run(repo, &["hash-object", "-w", "--stdin"], &[], Some(bytes))?;
        let index =
            std::env::temp_dir().join(format!("vibecheck-adopt-index-{}", std::process::id()));
        let index_str = index.to_string_lossy().to_string();
        let ienv = [("GIT_INDEX_FILE", index_str.as_str())];
        let result = (|| {
            run(repo, &["read-tree", commit], &ienv, None)?;
            run(
                repo,
                &[
                    "update-index",
                    "--add",
                    "--cacheinfo",
                    &format!("100644,{blob},{path}"),
                ],
                &ienv,
                None,
            )?;
            let tree = run(repo, &["write-tree"], &ienv, None)?;
            let who = [
                ("GIT_AUTHOR_NAME", "vibecheck adopt"),
                ("GIT_AUTHOR_EMAIL", "adopt@vibecheck.invalid"),
                ("GIT_AUTHOR_DATE", "1970-01-01T00:00:00Z"),
                ("GIT_COMMITTER_NAME", "vibecheck adopt"),
                ("GIT_COMMITTER_EMAIL", "adopt@vibecheck.invalid"),
                ("GIT_COMMITTER_DATE", "1970-01-01T00:00:00Z"),
            ];
            run(
                repo,
                &[
                    "commit-tree",
                    &tree,
                    "-p",
                    commit,
                    "-m",
                    &format!("vibecheck adopt: {commit} with {path}"),
                ],
                &who,
                None,
            )
        })();
        std::fs::remove_file(&index).ok();
        result
    }
}
