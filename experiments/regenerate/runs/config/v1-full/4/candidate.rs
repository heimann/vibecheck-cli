//! Parses and bounds-checks `vibecheck.toml`.
//!
//! Available crates: `serde` (with derive) and `toml`.

#[allow(unused_imports)]
use self::limits::{
    DEFAULT_TIMEOUT_SECS, MAX_CACHE_DIRS, MAX_CHECKS, MAX_COMMAND_BYTES, MAX_CONFIG_BYTES,
    MAX_ENV_PASS, MAX_ID_BYTES, MAX_KIND_BYTES, MAX_LOCKS, MAX_PARALLEL, MAX_RUN_SECS,
    MAX_SETUP_STEPS, MAX_TIMEOUT_SECS,
};

/// Bounds from vibecheck's `limits.rs` (TigerStyle): exceeding any of them is an
/// error, never a silent truncation.
pub mod limits {
    pub const MAX_CONFIG_BYTES: u64 = 64 * 1024;
    pub const MAX_SETUP_STEPS: usize = 16;
    pub const MAX_CHECKS: usize = 64;
    pub const MAX_COMMAND_BYTES: usize = 4096;
    pub const MAX_ID_BYTES: usize = 64;
    pub const MAX_KIND_BYTES: usize = 64;
    pub const DEFAULT_TIMEOUT_SECS: u64 = 900;
    pub const MAX_TIMEOUT_SECS: u64 = 3600;
    pub const MAX_RUN_SECS: u64 = 7200;
    pub const MAX_PARALLEL: u64 = 16;
    pub const MAX_LOCKS: usize = 8;
    pub const MAX_ENV_PASS: usize = 64;
    pub const MAX_CACHE_DIRS: usize = 16;
}

pub const CONFIG_FILE: &str = "vibecheck.toml";

/// One command to run: a setup step or a check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub kind: String,
    pub run: String,
    pub required: bool,
    pub timeout_ms: u64,
    /// Path of the log relative to the bundle directory.
    pub log_path: String,
    /// Checks that share a lock never run at the same time.
    pub locks: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub env_pass: Vec<String>,
    pub cache_dirs: Vec<String>,
    pub setup: Vec<Step>,
    pub checks: Vec<Step>,
    /// How many checks may run at once, 1 to `MAX_PARALLEL`.
    pub parallel: usize,
    /// Where each checkout's run log is published after every run.
    pub runs: Option<RunsTarget>,
}

/// A git remote and branch that collect every checkout's `runs.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunsTarget {
    pub remote: String,
    pub branch: String,
    /// Also push each run's bundle and logs under `refs/vibecheck/results/`.
    pub full_results: bool,
}

impl Config {
    /// Setup steps first, then checks, in the order they run.
    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.setup.iter().chain(self.checks.iter())
    }
}

/// Longest accepted environment variable name, cache dir, remote, or branch.
const MAX_NAME_BYTES: usize = 256;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    version: i64,
    parallel: Option<i64>,
    #[serde(default)]
    env: RawEnv,
    #[serde(default)]
    setup: Vec<RawSetup>,
    #[serde(default)]
    check: Vec<RawCheck>,
    runs: Option<RawRuns>,
}

#[derive(serde::Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawEnv {
    #[serde(default)]
    pass: Vec<String>,
    #[serde(default)]
    cache_dirs: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSetup {
    run: String,
    timeout_secs: Option<u64>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCheck {
    id: String,
    kind: String,
    run: String,
    required: bool,
    timeout_secs: Option<u64>,
    #[serde(default)]
    locks: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRuns {
    remote: String,
    branch: String,
    #[serde(default)]
    full_results: bool,
}

pub fn setup_id(index: usize) -> String {
    format!("setup-{index}")
}

pub fn setup_log_path(index: usize) -> String {
    format!("logs/setup/{index}.log")
}

pub fn check_log_path(id: &str) -> String {
    format!("logs/{id}.log")
}

pub fn parse(bytes: &[u8]) -> Result<Config, String> {
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(format!(
            "{CONFIG_FILE} is {} bytes; the limit is {MAX_CONFIG_BYTES}",
            bytes.len()
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("{CONFIG_FILE} is not UTF-8: {e}"))?;
    let raw: RawConfig =
        toml::from_str(text).map_err(|e| format!("{CONFIG_FILE} is invalid: {e}"))?;

    if raw.version != 0 {
        return Err(format!("version must be 0, not {}", raw.version));
    }

    let parallel = match raw.parallel {
        None => 1,
        Some(n) if n >= 1 && (n as u64) <= MAX_PARALLEL => n as usize,
        Some(n) => return Err(format!("parallel must be 1 to {MAX_PARALLEL}, not {n}")),
    };

    if raw.env.pass.len() > MAX_ENV_PASS {
        return Err(format!("env.pass lists more than {MAX_ENV_PASS} variables"));
    }
    for (i, name) in raw.env.pass.iter().enumerate() {
        check_env_name(name)?;
        if raw.env.pass[..i].contains(name) {
            return Err(format!("env.pass lists {name:?} twice"));
        }
    }

    if raw.env.cache_dirs.len() > MAX_CACHE_DIRS {
        return Err(format!("env.cache_dirs lists more than {MAX_CACHE_DIRS} directories"));
    }
    for (i, dir) in raw.env.cache_dirs.iter().enumerate() {
        check_cache_dir(dir)?;
        if raw.env.cache_dirs[..i].contains(dir) {
            return Err(format!("env.cache_dirs lists {dir:?} twice"));
        }
    }

    if raw.setup.len() > MAX_SETUP_STEPS {
        return Err(format!("more than {MAX_SETUP_STEPS} setup steps"));
    }
    if raw.check.len() > MAX_CHECKS {
        return Err(format!("more than {MAX_CHECKS} checks"));
    }

    let mut total_secs: u64 = 0;
    let mut setup = Vec::with_capacity(raw.setup.len());
    for (i, s) in raw.setup.into_iter().enumerate() {
        let index = i + 1;
        let id = setup_id(index);
        check_run(&id, &s.run)?;
        let secs = check_timeout(&id, s.timeout_secs)?;
        total_secs += secs;
        setup.push(Step {
            id,
            kind: "setup".to_string(),
            run: s.run,
            required: true,
            timeout_ms: secs * 1000,
            log_path: setup_log_path(index),
            locks: Vec::new(),
        });
    }

    let mut checks: Vec<Step> = Vec::with_capacity(raw.check.len());
    for c in raw.check {
        check_id(&c.id)?;
        if checks.iter().any(|s| s.id == c.id) || setup.iter().any(|s| s.id == c.id) {
            return Err(format!("check id {:?} is used twice", c.id));
        }
        check_kind(&c.id, &c.kind)?;
        check_run(&c.id, &c.run)?;
        let secs = check_timeout(&c.id, c.timeout_secs)?;
        total_secs += secs;
        if c.locks.len() > MAX_LOCKS {
            return Err(format!("check {:?} lists more than {MAX_LOCKS} locks", c.id));
        }
        for (i, lock) in c.locks.iter().enumerate() {
            check_lock(&c.id, lock)?;
            if c.locks[..i].contains(lock) {
                return Err(format!("check {:?} lists lock {lock:?} twice", c.id));
            }
        }
        checks.push(Step {
            log_path: check_log_path(&c.id),
            id: c.id,
            kind: c.kind,
            run: c.run,
            required: c.required,
            timeout_ms: secs * 1000,
            locks: c.locks,
        });
    }

    if total_secs > MAX_RUN_SECS {
        return Err(format!(
            "all timeouts together are {total_secs} s; the limit is {MAX_RUN_SECS} s"
        ));
    }
    if !checks.iter().any(|s| s.required) {
        return Err("no check is required, so nothing could pass".to_string());
    }

    let runs = match raw.runs {
        None => None,
        Some(r) => {
            check_ref_name("runs.remote", &r.remote)?;
            check_ref_name("runs.branch", &r.branch)?;
            Some(RunsTarget {
                remote: r.remote,
                branch: r.branch,
                full_results: r.full_results,
            })
        }
    };

    Ok(Config {
        env_pass: raw.env.pass,
        cache_dirs: raw.env.cache_dirs,
        setup,
        checks,
        parallel,
        runs,
    })
}

/// A check id names its log file, so it must be a single safe path component:
/// ASCII letters, digits, '-' and '_', starting with a letter or digit.
pub fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("check id is empty".to_string());
    }
    if id.len() > MAX_ID_BYTES {
        return Err(format!("check id {id:?} is longer than {MAX_ID_BYTES} bytes"));
    }
    let ok_char = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let starts_ok = id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    if !starts_ok || !id.chars().all(ok_char) {
        return Err(format!(
            "check id {id:?} must be ASCII letters, digits, '-' and '_', starting with a letter or digit"
        ));
    }
    Ok(())
}

fn check_kind(id: &str, kind: &str) -> Result<(), String> {
    if kind.trim().is_empty() {
        return Err(format!("check {id:?} has an empty kind"));
    }
    if kind.len() > MAX_KIND_BYTES {
        return Err(format!("check {id:?} kind is longer than {MAX_KIND_BYTES} bytes"));
    }
    if kind.chars().any(char::is_control) {
        return Err(format!("check {id:?} kind contains a control character"));
    }
    Ok(())
}

fn check_run(id: &str, run: &str) -> Result<(), String> {
    if run.trim().is_empty() {
        return Err(format!("{id} has an empty run command"));
    }
    if run.len() > MAX_COMMAND_BYTES {
        return Err(format!("{id} run command is longer than {MAX_COMMAND_BYTES} bytes"));
    }
    if run.contains('\0') {
        return Err(format!("{id} run command contains a NUL byte"));
    }
    Ok(())
}

fn check_timeout(id: &str, secs: Option<u64>) -> Result<u64, String> {
    let secs = secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
    if secs == 0 || secs > MAX_TIMEOUT_SECS {
        return Err(format!(
            "{id} timeout_secs must be 1 to {MAX_TIMEOUT_SECS}, not {secs}"
        ));
    }
    Ok(secs)
}

fn check_lock(id: &str, lock: &str) -> Result<(), String> {
    let ok_char = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    if lock.is_empty() || lock.len() > MAX_ID_BYTES || !lock.chars().all(ok_char) {
        return Err(format!(
            "check {id:?} lock {lock:?} must be 1 to {MAX_ID_BYTES} lowercase letters, digits, '-' and '_'"
        ));
    }
    Ok(())
}

fn check_env_name(name: &str) -> Result<(), String> {
    let starts_ok = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    let ok_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    if name.len() > MAX_NAME_BYTES || !starts_ok || !name.chars().all(ok_char) {
        return Err(format!("env.pass entry {name:?} is not a valid variable name"));
    }
    Ok(())
}

/// A plain relative path inside the worktree: '/'-separated normal components,
/// none of them empty, "." or "..", and not inside `.git`.
fn check_cache_dir(dir: &str) -> Result<(), String> {
    let bad = |why: &str| Err(format!("env.cache_dirs entry {dir:?} {why}"));
    if dir.is_empty() {
        return bad("is empty");
    }
    if dir.len() > MAX_NAME_BYTES {
        return bad(&format!("is longer than {MAX_NAME_BYTES} bytes"));
    }
    if dir.contains('\\') || dir.chars().any(char::is_control) {
        return bad("contains a backslash or control character");
    }
    if dir.starts_with('/') {
        return bad("is absolute");
    }
    for (i, part) in dir.split('/').enumerate() {
        if part.is_empty() || part == "." || part == ".." {
            return bad("must be a plain relative path inside the worktree");
        }
        if i == 0 && part == ".git" {
            return bad("is inside .git");
        }
    }
    Ok(())
}

fn check_ref_name(what: &str, name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > MAX_NAME_BYTES
        || name.starts_with('-')
        || name.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(format!(
            "{what} {name:?} must be non-empty, not start with '-', and have no whitespace"
        ));
    }
    Ok(())
}
