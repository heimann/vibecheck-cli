//! Parses and bounds-checks `vibecheck.toml`.
//!
//! Available crates: `serde` (with derive) and `toml`.

#[allow(unused_imports)]
use self::limits::{
    DEFAULT_TIMEOUT_SECS, MAX_CACHE_DIRS, MAX_CHECKS, MAX_COMMAND_BYTES, MAX_CONFIG_BYTES,
    MAX_ENV_PASS, MAX_ID_BYTES, MAX_KIND_BYTES, MAX_LOCKS, MAX_PARALLEL, MAX_RUN_SECS,
    MAX_SETUP_STEPS, MAX_TIMEOUT_SECS,
};

use serde::Deserialize;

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

/// The id of the setup step at zero-based position `index`: `setup-1` first.
pub fn setup_id(index: usize) -> String {
    format!("setup-{}", index + 1)
}

/// The log of the setup step at zero-based position `index`: `logs/setup/1.log` first.
pub fn setup_log_path(index: usize) -> String {
    format!("logs/setup/{}.log", index + 1)
}

/// The log of a check, given an id that passed `check_id`.
pub fn check_log_path(id: &str) -> String {
    format!("logs/{id}.log")
}

// The file as written. Every table denies unknown keys so a typo is an error,
// never a silently ignored setting.

#[derive(Deserialize)]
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

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawEnv {
    #[serde(default)]
    pass: Vec<String>,
    #[serde(default)]
    cache_dirs: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSetup {
    run: String,
    timeout_secs: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCheck {
    id: String,
    kind: String,
    run: String,
    required: bool,
    timeout_secs: Option<i64>,
    #[serde(default)]
    locks: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRuns {
    remote: String,
    branch: String,
    #[serde(default)]
    full_results: bool,
}

pub fn parse(bytes: &[u8]) -> Result<Config, String> {
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(format!(
            "{CONFIG_FILE}: {} bytes, more than the limit of {MAX_CONFIG_BYTES}",
            bytes.len()
        ));
    }
    let text =
        std::str::from_utf8(bytes).map_err(|e| format!("{CONFIG_FILE}: not UTF-8: {e}"))?;
    let raw: RawConfig =
        toml::from_str(text).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;

    if raw.version != 0 {
        return Err(format!(
            "{CONFIG_FILE}: version = {}, but only version 0 is supported",
            raw.version
        ));
    }

    let parallel = raw.parallel.unwrap_or(1);
    if parallel < 1 || parallel as u64 > MAX_PARALLEL {
        return Err(format!(
            "{CONFIG_FILE}: parallel = {parallel}, must be 1 to {MAX_PARALLEL}"
        ));
    }

    let env_pass = check_env_pass(raw.env.pass)?;
    let cache_dirs = check_cache_dirs(raw.env.cache_dirs)?;

    if raw.setup.len() > MAX_SETUP_STEPS {
        return Err(format!(
            "{CONFIG_FILE}: {} setup steps, more than the limit of {MAX_SETUP_STEPS}",
            raw.setup.len()
        ));
    }
    if raw.check.len() > MAX_CHECKS {
        return Err(format!(
            "{CONFIG_FILE}: {} checks, more than the limit of {MAX_CHECKS}",
            raw.check.len()
        ));
    }

    let mut total_secs: u64 = 0;
    let mut setup = Vec::with_capacity(raw.setup.len());
    for (index, s) in raw.setup.into_iter().enumerate() {
        let id = setup_id(index);
        check_run(&id, &s.run)?;
        let secs = check_timeout(&id, s.timeout_secs)?;
        total_secs = add_secs(total_secs, secs)?;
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
        if checks.iter().any(|s| s.id == c.id) {
            return Err(format!("{CONFIG_FILE}: check id {:?} is used twice", c.id));
        }
        if setup.iter().any(|s| s.id == c.id) {
            return Err(format!(
                "{CONFIG_FILE}: check id {:?} is the id of a setup step",
                c.id
            ));
        }
        if c.kind.is_empty() || c.kind.len() > MAX_KIND_BYTES {
            return Err(format!(
                "{CONFIG_FILE}: check {:?}: kind must be 1 to {MAX_KIND_BYTES} bytes",
                c.id
            ));
        }
        if c.kind.chars().any(char::is_control) {
            return Err(format!(
                "{CONFIG_FILE}: check {:?}: kind has a control character",
                c.id
            ));
        }
        check_run(&c.id, &c.run)?;
        let secs = check_timeout(&c.id, c.timeout_secs)?;
        total_secs = add_secs(total_secs, secs)?;
        check_locks(&c.id, &c.locks)?;
        let log_path = check_log_path(&c.id);
        checks.push(Step {
            id: c.id,
            kind: c.kind,
            run: c.run,
            required: c.required,
            timeout_ms: secs * 1000,
            log_path,
            locks: c.locks,
        });
    }

    if !checks.iter().any(|s| s.required) {
        return Err(format!(
            "{CONFIG_FILE}: no check has required = true, so nothing could pass"
        ));
    }

    let runs = match raw.runs {
        None => None,
        Some(r) => {
            check_git_name("runs.remote", &r.remote)?;
            check_git_name("runs.branch", &r.branch)?;
            Some(RunsTarget {
                remote: r.remote,
                branch: r.branch,
                full_results: r.full_results,
            })
        }
    };

    Ok(Config {
        env_pass,
        cache_dirs,
        setup,
        checks,
        parallel: parallel as usize,
        runs,
    })
}

/// A check id names its log file, so it must be a plain file-name stem:
/// 1 to `MAX_ID_BYTES` ASCII letters, digits, '-' and '_'.
pub fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(format!(
            "check id {id:?} must be 1 to {MAX_ID_BYTES} bytes"
        ));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "check id {id:?} may hold only ASCII letters, digits, '-' and '_'"
        ));
    }
    Ok(())
}

fn check_run(id: &str, run: &str) -> Result<(), String> {
    if run.trim().is_empty() {
        return Err(format!("{CONFIG_FILE}: {id}: run is empty"));
    }
    if run.len() > MAX_COMMAND_BYTES {
        return Err(format!(
            "{CONFIG_FILE}: {id}: run is {} bytes, more than the limit of {MAX_COMMAND_BYTES}",
            run.len()
        ));
    }
    if run.contains('\0') {
        return Err(format!("{CONFIG_FILE}: {id}: run contains a NUL byte"));
    }
    Ok(())
}

/// Returns the step's timeout in seconds.
fn check_timeout(id: &str, timeout_secs: Option<i64>) -> Result<u64, String> {
    let secs = timeout_secs.unwrap_or(DEFAULT_TIMEOUT_SECS as i64);
    if secs < 1 || secs as u64 > MAX_TIMEOUT_SECS {
        return Err(format!(
            "{CONFIG_FILE}: {id}: timeout_secs = {secs}, must be 1 to {MAX_TIMEOUT_SECS}"
        ));
    }
    Ok(secs as u64)
}

fn add_secs(total: u64, secs: u64) -> Result<u64, String> {
    let sum = total.saturating_add(secs);
    if sum > MAX_RUN_SECS {
        return Err(format!(
            "{CONFIG_FILE}: all timeouts together exceed the limit of {MAX_RUN_SECS} s"
        ));
    }
    Ok(sum)
}

fn check_locks(id: &str, locks: &[String]) -> Result<(), String> {
    if locks.len() > MAX_LOCKS {
        return Err(format!(
            "{CONFIG_FILE}: check {id:?}: {} locks, more than the limit of {MAX_LOCKS}",
            locks.len()
        ));
    }
    for (i, lock) in locks.iter().enumerate() {
        if lock.is_empty() || lock.len() > MAX_ID_BYTES {
            return Err(format!(
                "{CONFIG_FILE}: check {id:?}: lock {lock:?} must be 1 to {MAX_ID_BYTES} bytes"
            ));
        }
        if !lock
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(format!(
                "{CONFIG_FILE}: check {id:?}: lock {lock:?} may hold only lowercase letters, digits, '-' and '_'"
            ));
        }
        if locks[..i].contains(lock) {
            return Err(format!(
                "{CONFIG_FILE}: check {id:?}: lock {lock:?} is listed twice"
            ));
        }
    }
    Ok(())
}

fn check_env_pass(pass: Vec<String>) -> Result<Vec<String>, String> {
    if pass.len() > MAX_ENV_PASS {
        return Err(format!(
            "{CONFIG_FILE}: env.pass has {} names, more than the limit of {MAX_ENV_PASS}",
            pass.len()
        ));
    }
    for (i, name) in pass.iter().enumerate() {
        if name.is_empty()
            || name.len() > MAX_ID_BYTES
            || name.contains('=')
            || name.contains('\0')
        {
            return Err(format!(
                "{CONFIG_FILE}: env.pass: {name:?} is not a valid variable name"
            ));
        }
        if pass[..i].contains(name) {
            return Err(format!("{CONFIG_FILE}: env.pass: {name:?} is listed twice"));
        }
    }
    Ok(pass)
}

fn check_cache_dirs(dirs: Vec<String>) -> Result<Vec<String>, String> {
    if dirs.len() > MAX_CACHE_DIRS {
        return Err(format!(
            "{CONFIG_FILE}: env.cache_dirs has {} entries, more than the limit of {MAX_CACHE_DIRS}",
            dirs.len()
        ));
    }
    for (i, dir) in dirs.iter().enumerate() {
        let plain = !dir.is_empty()
            && dir.len() <= MAX_COMMAND_BYTES
            && !dir.contains('\\')
            && !dir.contains('\0')
            && dir
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if !plain {
            return Err(format!(
                "{CONFIG_FILE}: env.cache_dirs: {dir:?} must be a plain relative path inside the worktree"
            ));
        }
        if dirs[..i].contains(dir) {
            return Err(format!(
                "{CONFIG_FILE}: env.cache_dirs: {dir:?} is listed twice"
            ));
        }
    }
    Ok(dirs)
}

fn check_git_name(what: &str, value: &str) -> Result<(), String> {
    let ok = !value.is_empty()
        && value.len() <= MAX_COMMAND_BYTES
        && !value.starts_with('-')
        && !value.chars().any(|c| c.is_whitespace() || c.is_control());
    if !ok {
        return Err(format!("{CONFIG_FILE}: {what} = {value:?} is not valid"));
    }
    Ok(())
}
