//! The real `vibecheck_adopt::traits::Host`: GitHub through the `gh` CLI,
//! and git plumbing for replays.

use std::io::Write as _;
use std::path::{Path, PathBuf};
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
    fn start_postgres(&self, users: &[String]) -> Fallible<(u16, PathBuf)> {
        let Some((user, others)) = users.split_first() else {
            return Err("no database user to start PostgreSQL with".into());
        };
        let port = std::net::TcpListener::bind(("127.0.0.1", 0))
            .and_then(|l| l.local_addr())
            .map_err(|e| format!("no free port: {e}"))?
            .port();
        let dir =
            std::env::temp_dir().join(format!("vibecheck-replay-db-{}-{port}", std::process::id()));
        // A leftover from a killed run; initdb fails on it if it stays.
        let _left = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let data = dir.join("data");
        let started = postgres(
            "initdb",
            &[
                "-D".as_ref(),
                data.as_os_str(),
                "-U".as_ref(),
                user.as_ref(),
                "--auth=trust".as_ref(),
                "-E".as_ref(),
                "UTF8".as_ref(),
                "--no-sync".as_ref(),
            ],
        )
        .and_then(|()| {
            // A socket in its own directory, and no disk syncs: the
            // server is thrown away after the replay.
            let opts = format!(
                "-p {port} -k {} -c listen_addresses=localhost -c fsync=off -c max_connections=200",
                dir.display()
            );
            postgres(
                "pg_ctl",
                &[
                    "-D".as_ref(),
                    data.as_os_str(),
                    "-l".as_ref(),
                    dir.join("server.log").as_os_str(),
                    "-w".as_ref(),
                    "-o".as_ref(),
                    opts.as_ref(),
                    "start".as_ref(),
                ],
            )
        });
        let port_s = port.to_string();
        let started = started.and_then(|()| {
            others.iter().try_for_each(|u| {
                postgres(
                    "createuser",
                    &[
                        "-s".as_ref(),
                        "-h".as_ref(),
                        dir.as_os_str(),
                        "-p".as_ref(),
                        port_s.as_ref(),
                        "-U".as_ref(),
                        user.as_ref(),
                        u.as_ref(),
                    ],
                )
            })
        });
        match started {
            Ok(()) => Ok((port, dir)),
            Err(e) => {
                self.stop_postgres(&dir);
                Err(e)
            }
        }
    }

    fn stop_postgres(&self, dir: &Path) {
        let data = dir.join("data");
        if data.join("postmaster.pid").exists() {
            // A server that will not stop is killed with its directory below.
            let _stopped = postgres(
                "pg_ctl",
                &[
                    "-D".as_ref(),
                    data.as_os_str(),
                    "-m".as_ref(),
                    "immediate".as_ref(),
                    "-w".as_ref(),
                    "stop".as_ref(),
                ],
            );
        }
        let _removed = std::fs::remove_dir_all(dir);
    }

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

/// Where one of PostgreSQL's server programs is: on PATH, or else in the
/// directory `pg_config --bindir` names, as on Debian, which keeps
/// `initdb` and `pg_ctl` in /usr/lib/postgresql/<version>/bin and puts
/// only the clients and `pg_config` on PATH.
fn postgres_program(program: &str) -> std::ffi::OsString {
    let on_path = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()));
    if on_path {
        return program.into();
    }
    let bindir = Command::new("pg_config")
        .arg("--bindir")
        .stdin(Stdio::null())
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|d| !d.is_empty());
    match bindir {
        Some(d) => Path::new(&d).join(program).into_os_string(),
        None => program.into(),
    }
}

/// Runs one of PostgreSQL's programs, found by `postgres_program`; on
/// failure, the last lines it printed.
fn postgres(program: &str, args: &[&std::ffi::OsStr]) -> Fallible<()> {
    let out = Command::new(postgres_program(program))
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stderr);
    let tail: Vec<&str> = text.lines().rev().take(3).collect();
    Err(format!(
        "{program} failed: {}",
        tail.into_iter().rev().collect::<Vec<_>>().join(" / ")
    ))
}
