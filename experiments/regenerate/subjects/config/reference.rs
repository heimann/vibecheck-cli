//! Parses and bounds-checks `vibecheck.toml`.
//!
//! Unknown keys are errors: a typo such as `requird = true` must not quietly
//! turn a required check into an optional one.

use serde::Deserialize;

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

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    version: i64,
    /// How many checks may run at once; setup always runs one at a time.
    parallel: Option<u64>,
    #[serde(default)]
    env: RawEnv,
    #[serde(default)]
    setup: Vec<RawSetup>,
    #[serde(default)]
    check: Vec<RawCheck>,
    runs: Option<RawRuns>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRuns {
    remote: String,
    branch: String,
    /// Mandatory: whether logs leave the machine is a choice, not a default.
    full_results: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnv {
    #[serde(default)]
    pass: Vec<String>,
    #[serde(default)]
    cache_dirs: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSetup {
    run: String,
    timeout_secs: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCheck {
    id: String,
    kind: String,
    run: String,
    /// Mandatory: a missing value has no safe default.
    required: bool,
    timeout_secs: Option<u64>,
    #[serde(default)]
    locks: Vec<String>,
}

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

pub fn setup_id(index: usize) -> String {
    format!("setup-{}", index + 1)
}

pub fn setup_log_path(index: usize) -> String {
    format!("logs/setup/{}.log", index + 1)
}

pub fn check_log_path(id: &str) -> String {
    format!("logs/{id}.log")
}

pub fn parse(bytes: &[u8]) -> Result<Config, String> {
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(format!(
            "{CONFIG_FILE} is larger than {MAX_CONFIG_BYTES} bytes"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{CONFIG_FILE} is not UTF-8"))?;
    let raw: RawConfig = toml::from_str(text).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;
    if raw.version != 0 {
        return Err(format!(
            "{CONFIG_FILE}: version must be 0, found {}",
            raw.version
        ));
    }
    let env_pass = check_env_pass(raw.env.pass)?;
    let cache_dirs = check_cache_dirs(raw.env.cache_dirs)?;
    let setup = convert_setup(raw.setup)?;
    let checks = convert_checks(raw.check)?;
    let runs = raw.runs.map(check_runs).transpose()?;
    let parallel = match raw.parallel.unwrap_or(1) {
        n @ 1..=MAX_PARALLEL => n as usize,
        n => {
            return Err(format!(
                "{CONFIG_FILE}: parallel must be 1 to {MAX_PARALLEL}, found {n}"
            ))
        }
    };
    let config = Config {
        env_pass,
        cache_dirs,
        setup,
        checks,
        parallel,
        runs,
    };
    let total_ms: u64 = config.steps().map(|s| s.timeout_ms).sum();
    if total_ms > MAX_RUN_SECS * 1000 {
        return Err(format!(
            "{CONFIG_FILE}: the timeouts add up to {} s, more than the {MAX_RUN_SECS} s a run may take \
             (setup steps without timeout_secs count {DEFAULT_TIMEOUT_SECS} s)",
            total_ms / 1000
        ));
    }
    assert!(config.checks.iter().any(|c| c.required));
    Ok(config)
}

fn check_env_pass(names: Vec<String>) -> Result<Vec<String>, String> {
    if names.len() > MAX_ENV_PASS {
        return Err(format!("env.pass lists more than {MAX_ENV_PASS} variables"));
    }
    for (i, name) in names.iter().enumerate() {
        let valid_first = name
            .bytes()
            .next()
            .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic());
        let valid_rest = name.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric());
        if !valid_first || !valid_rest || name.len() > MAX_ID_BYTES {
            return Err(format!("env.pass: invalid variable name {name:?}"));
        }
        if names[..i].contains(name) {
            return Err(format!("env.pass: {name} is listed twice"));
        }
    }
    Ok(names)
}

/// A cache dir is a plain relative path inside the worktree, such as `target`.
fn check_cache_dirs(dirs: Vec<String>) -> Result<Vec<String>, String> {
    if dirs.len() > MAX_CACHE_DIRS {
        return Err(format!(
            "env.cache_dirs lists more than {MAX_CACHE_DIRS} directories"
        ));
    }
    for (i, dir) in dirs.iter().enumerate() {
        let segments_ok = dir
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != ".." && s != ".git");
        let chars_ok = dir
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.' || b == b'/');
        if dir.is_empty() || dir.len() > MAX_ID_BYTES || !segments_ok || !chars_ok {
            return Err(format!("env.cache_dirs: invalid directory {dir:?}"));
        }
        if dirs[..i].contains(dir) {
            return Err(format!("env.cache_dirs: {dir} is listed twice"));
        }
        // Caches move in and out whole, so one inside another would move twice.
        let nested = dirs[..i]
            .iter()
            .find(|d| dir.starts_with(&format!("{d}/")) || d.starts_with(&format!("{dir}/")));
        if let Some(other) = nested {
            return Err(format!("env.cache_dirs: {dir} and {other} are nested"));
        }
    }
    Ok(dirs)
}

/// Remote and branch names reach git as arguments, so they are plain names
/// that cannot be read as options or as more than one ref.
fn check_runs(raw: RawRuns) -> Result<RunsTarget, String> {
    for (what, name) in [("runs.remote", &raw.remote), ("runs.branch", &raw.branch)] {
        let chars_ok = name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.' || b == b'/');
        let shape_ok = !name.starts_with(['-', '/', '.'])
            && !name.ends_with(['/', '.'])
            && !name.contains("..")
            && !name.contains("//")
            && !name.ends_with(".lock");
        if name.is_empty() || name.len() > MAX_ID_BYTES || !chars_ok || !shape_ok {
            return Err(format!("{what}: invalid name {name:?}"));
        }
    }
    Ok(RunsTarget {
        remote: raw.remote,
        branch: raw.branch,
        full_results: raw.full_results,
    })
}

fn convert_setup(raw: Vec<RawSetup>) -> Result<Vec<Step>, String> {
    if raw.len() > MAX_SETUP_STEPS {
        return Err(format!("more than {MAX_SETUP_STEPS} [[setup]] steps"));
    }
    let mut steps = Vec::with_capacity(raw.len());
    for (i, s) in raw.into_iter().enumerate() {
        let id = setup_id(i);
        check_command(&id, &s.run)?;
        let timeout_ms = timeout_ms(&id, s.timeout_secs)?;
        let log_path = setup_log_path(i);
        steps.push(Step {
            id,
            kind: "setup".into(),
            run: s.run,
            required: true,
            timeout_ms,
            log_path,
            locks: Vec::new(),
        });
    }
    Ok(steps)
}

fn convert_checks(raw: Vec<RawCheck>) -> Result<Vec<Step>, String> {
    if raw.is_empty() || raw.len() > MAX_CHECKS {
        return Err(format!(
            "{CONFIG_FILE} must list 1 to {MAX_CHECKS} [[check]] entries"
        ));
    }
    if !raw.iter().any(|c| c.required) {
        return Err(format!(
            "{CONFIG_FILE} has no required check, so nothing could pass"
        ));
    }
    let mut steps: Vec<Step> = Vec::with_capacity(raw.len());
    for c in raw {
        check_id(&c.id)?;
        if steps.iter().any(|s| s.id == c.id) {
            return Err(format!("check id {:?} is used twice", c.id));
        }
        if c.kind.is_empty()
            || c.kind.len() > MAX_KIND_BYTES
            || c.kind.chars().any(char::is_control)
        {
            return Err(format!("check {}: invalid kind {:?}", c.id, c.kind));
        }
        check_command(&c.id, &c.run)?;
        let timeout_ms = timeout_ms(&c.id, c.timeout_secs)?;
        check_locks(&c.id, &c.locks)?;
        let log_path = check_log_path(&c.id);
        steps.push(Step {
            id: c.id,
            kind: c.kind,
            run: c.run,
            required: c.required,
            timeout_ms,
            log_path,
            locks: c.locks,
        });
    }
    Ok(steps)
}

/// Ids name log files, so they are restricted to a safe file-name alphabet.
pub fn check_id(id: &str) -> Result<(), String> {
    let chars_ok = id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    let first_ok = id
        .bytes()
        .next()
        .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    if !chars_ok || !first_ok || id.len() > MAX_ID_BYTES || id.starts_with("setup-") {
        return Err(format!(
            "invalid check id {id:?}: use lowercase letters, digits, '-' and '_', \
             at most {MAX_ID_BYTES} bytes, not starting with \"setup-\""
        ));
    }
    Ok(())
}

/// A lock is only a name that checks share, such as `test-db` or `docker`.
fn check_locks(id: &str, locks: &[String]) -> Result<(), String> {
    if locks.len() > MAX_LOCKS {
        return Err(format!("{id}: more than {MAX_LOCKS} locks"));
    }
    for (i, lock) in locks.iter().enumerate() {
        let chars_ok = lock
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if lock.is_empty() || lock.len() > MAX_ID_BYTES || !chars_ok {
            return Err(format!(
                "{id}: invalid lock {lock:?}: use lowercase letters, digits, '-' and '_'"
            ));
        }
        if locks[..i].contains(lock) {
            return Err(format!("{id}: lock {lock} is listed twice"));
        }
    }
    Ok(())
}

fn check_command(id: &str, run: &str) -> Result<(), String> {
    if run.trim().is_empty() || run.len() > MAX_COMMAND_BYTES || run.contains('\0') {
        return Err(format!(
            "{id}: run must be 1 to {MAX_COMMAND_BYTES} bytes with no NUL"
        ));
    }
    Ok(())
}

fn timeout_ms(id: &str, secs: Option<u64>) -> Result<u64, String> {
    let secs = secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
    if secs == 0 || secs > MAX_TIMEOUT_SECS {
        return Err(format!(
            "{id}: timeout_secs must be 1 to {MAX_TIMEOUT_SECS}"
        ));
    }
    Ok(secs * 1000)
}
