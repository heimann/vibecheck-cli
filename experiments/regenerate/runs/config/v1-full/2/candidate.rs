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

/// Id of the setup step at zero-based position `index`: `setup-1`, `setup-2`, ...
pub fn setup_id(index: usize) -> String {
    format!("setup-{}", u128::from(index as u64) + 1)
}

/// Log of the setup step at zero-based position `index`: `logs/setup/1.log`, ...
pub fn setup_log_path(index: usize) -> String {
    format!("logs/setup/{}.log", u128::from(index as u64) + 1)
}

/// Log of the check `id`, which must already have passed [`check_id`].
pub fn check_log_path(id: &str) -> String {
    format!("logs/{id}.log")
}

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
    timeout_secs: Option<i64>,
}

#[derive(serde::Deserialize)]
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

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRuns {
    remote: String,
    branch: String,
    #[serde(default)]
    full_results: bool,
}

/// Parses `vibecheck.toml` and checks every bound. Any problem is an error;
/// nothing is defaulted silently except the documented defaults.
pub fn parse(bytes: &[u8]) -> Result<Config, String> {
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(format!(
            "{CONFIG_FILE} is {} bytes, more than the limit of {MAX_CONFIG_BYTES}",
            bytes.len()
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("{CONFIG_FILE} is not UTF-8: {e}"))?;
    let raw: RawConfig = toml::from_str(text).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;

    if raw.version != 0 {
        return Err(format!("version must be 0, got {}", raw.version));
    }

    let parallel = match raw.parallel {
        None => 1,
        Some(n) if n >= 1 && n as u64 <= MAX_PARALLEL => n as usize,
        Some(n) => return Err(format!("parallel must be 1 to {MAX_PARALLEL}, got {n}")),
    };

    let env_pass = check_env_pass(raw.env.pass)?;
    let cache_dirs = check_cache_dirs(raw.env.cache_dirs)?;

    if raw.setup.len() > MAX_SETUP_STEPS {
        return Err(format!(
            "{} setup steps, more than the limit of {MAX_SETUP_STEPS}",
            raw.setup.len()
        ));
    }
    if raw.check.is_empty() {
        return Err("no [[check]] entries".to_string());
    }
    if raw.check.len() > MAX_CHECKS {
        return Err(format!("{} checks, more than the limit of {MAX_CHECKS}", raw.check.len()));
    }

    let mut total_secs: u64 = 0;
    let mut setup = Vec::with_capacity(raw.setup.len());
    for (index, s) in raw.setup.into_iter().enumerate() {
        let id = setup_id(index);
        check_command(&id, &s.run)?;
        let secs = check_timeout(&id, s.timeout_secs)?;
        total_secs += secs;
        setup.push(Step {
            log_path: setup_log_path(index),
            id,
            kind: "setup".to_string(),
            run: s.run,
            required: true,
            timeout_ms: secs * 1000,
            locks: Vec::new(),
        });
    }

    let mut checks: Vec<Step> = Vec::with_capacity(raw.check.len());
    for c in raw.check {
        check_id(&c.id)?;
        if checks.iter().any(|other| other.id == c.id) {
            return Err(format!("check id {:?} is used more than once", c.id));
        }
        if c.kind.is_empty() || c.kind.len() > MAX_KIND_BYTES {
            return Err(format!(
                "check {:?}: kind must be 1 to {MAX_KIND_BYTES} bytes",
                c.id
            ));
        }
        if c.kind.chars().any(|ch| ch.is_control()) {
            return Err(format!("check {:?}: kind contains a control character", c.id));
        }
        check_command(&c.id, &c.run)?;
        let secs = check_timeout(&c.id, c.timeout_secs)?;
        total_secs += secs;
        check_locks(&c.id, &c.locks)?;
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
            "all timeouts together are {total_secs} s, more than the limit of {MAX_RUN_SECS} s"
        ));
    }
    if !checks.iter().any(|c| c.required) {
        return Err("no check is required, so nothing could pass".to_string());
    }

    let runs = match raw.runs {
        None => None,
        Some(r) => {
            check_ref_part("runs.remote", &r.remote)?;
            check_ref_part("runs.branch", &r.branch)?;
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
        parallel,
        runs,
    })
}

/// A check id names its log file, so it must be a plain, short name:
/// ASCII letters, digits, '-' and '_', not starting with '-'.
pub fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() {
        return Err("check id is empty".to_string());
    }
    if id.len() > MAX_ID_BYTES {
        return Err(format!("check id {id:?} is longer than {MAX_ID_BYTES} bytes"));
    }
    if id.starts_with('-') {
        return Err(format!("check id {id:?} starts with '-'"));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "check id {id:?} may contain only ASCII letters, digits, '-' and '_'"
        ));
    }
    Ok(())
}

fn check_command(id: &str, run: &str) -> Result<(), String> {
    if run.trim().is_empty() {
        return Err(format!("{id}: run is empty"));
    }
    if run.len() > MAX_COMMAND_BYTES {
        return Err(format!("{id}: run is longer than {MAX_COMMAND_BYTES} bytes"));
    }
    if run.contains('\0') {
        return Err(format!("{id}: run contains a NUL byte"));
    }
    Ok(())
}

fn check_timeout(id: &str, secs: Option<i64>) -> Result<u64, String> {
    match secs {
        None => Ok(DEFAULT_TIMEOUT_SECS),
        Some(s) if s >= 1 && s as u64 <= MAX_TIMEOUT_SECS => Ok(s as u64),
        Some(s) => Err(format!(
            "{id}: timeout_secs must be 1 to {MAX_TIMEOUT_SECS}, got {s}"
        )),
    }
}

fn check_locks(id: &str, locks: &[String]) -> Result<(), String> {
    if locks.len() > MAX_LOCKS {
        return Err(format!("{id}: more than {MAX_LOCKS} locks"));
    }
    for (i, lock) in locks.iter().enumerate() {
        if lock.is_empty() || lock.len() > MAX_ID_BYTES {
            return Err(format!("{id}: lock names must be 1 to {MAX_ID_BYTES} bytes"));
        }
        if !lock
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(format!(
                "{id}: lock {lock:?} may contain only lowercase letters, digits, '-' and '_'"
            ));
        }
        if locks[..i].contains(lock) {
            return Err(format!("{id}: lock {lock:?} is listed more than once"));
        }
    }
    Ok(())
}

fn check_env_pass(pass: Vec<String>) -> Result<Vec<String>, String> {
    if pass.len() > MAX_ENV_PASS {
        return Err(format!("env.pass lists more than {MAX_ENV_PASS} names"));
    }
    for (i, name) in pass.iter().enumerate() {
        let valid = !name.is_empty()
            && name.len() <= MAX_ID_BYTES
            && !name.as_bytes()[0].is_ascii_digit()
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !valid {
            return Err(format!("env.pass: {name:?} is not a valid variable name"));
        }
        if pass[..i].contains(name) {
            return Err(format!("env.pass: {name:?} is listed more than once"));
        }
    }
    Ok(pass)
}

fn check_cache_dirs(dirs: Vec<String>) -> Result<Vec<String>, String> {
    if dirs.len() > MAX_CACHE_DIRS {
        return Err(format!("env.cache_dirs lists more than {MAX_CACHE_DIRS} paths"));
    }
    for (i, dir) in dirs.iter().enumerate() {
        let valid = !dir.is_empty()
            && dir.len() <= MAX_COMMAND_BYTES
            && !dir.contains('\\')
            && !dir.chars().any(|c| c.is_control())
            && dir
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if !valid {
            return Err(format!(
                "env.cache_dirs: {dir:?} must be a plain relative path inside the worktree"
            ));
        }
        if dirs[..i].contains(dir) {
            return Err(format!("env.cache_dirs: {dir:?} is listed more than once"));
        }
    }
    Ok(dirs)
}

fn check_ref_part(what: &str, value: &str) -> Result<(), String> {
    if value.is_empty() || value.len() > MAX_COMMAND_BYTES {
        return Err(format!("{what} must be 1 to {MAX_COMMAND_BYTES} bytes"));
    }
    if value.starts_with('-') || value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!(
            "{what} {value:?} must not start with '-' or contain whitespace"
        ));
    }
    Ok(())
}
