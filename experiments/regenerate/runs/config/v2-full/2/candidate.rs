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

pub fn setup_id(index: usize) -> String {
    format!("setup-{}", index + 1)
}

pub fn setup_log_path(index: usize) -> String {
    format!("logs/setup/{}.log", index + 1)
}

pub fn check_log_path(id: &str) -> String {
    format!("logs/{id}.log")
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    version: i64,
    parallel: Option<u64>,
    env: Option<RawEnv>,
    #[serde(default)]
    setup: Vec<RawSetup>,
    #[serde(default)]
    check: Vec<RawCheck>,
    runs: Option<RawRuns>,
}

#[derive(serde::Deserialize)]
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
    full_results: bool,
}

pub fn parse(bytes: &[u8]) -> Result<Config, String> {
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(format!(
            "{CONFIG_FILE}: {} bytes exceeds the limit of {MAX_CONFIG_BYTES}",
            bytes.len()
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("{CONFIG_FILE}: not UTF-8: {e}"))?;
    let raw: RawConfig = toml::from_str(text).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;

    if raw.version != 0 {
        return Err(format!("version must be 0, not {}", raw.version));
    }

    let parallel = raw.parallel.unwrap_or(1);
    if !(1..=MAX_PARALLEL).contains(&parallel) {
        return Err(format!("parallel must be 1 to {MAX_PARALLEL}, not {parallel}"));
    }
    let parallel = usize::try_from(parallel).map_err(|_| "parallel does not fit".to_string())?;

    let (env_pass, cache_dirs) = match raw.env {
        Some(env) => (env.pass, env.cache_dirs),
        None => (Vec::new(), Vec::new()),
    };
    check_env_pass(&env_pass)?;
    check_cache_dirs(&cache_dirs)?;

    if raw.setup.len() > MAX_SETUP_STEPS {
        return Err(format!(
            "{} setup steps exceed the limit of {MAX_SETUP_STEPS}",
            raw.setup.len()
        ));
    }
    if raw.check.is_empty() {
        return Err("at least one [[check]] is required".to_string());
    }
    if raw.check.len() > MAX_CHECKS {
        return Err(format!("{} checks exceed the limit of {MAX_CHECKS}", raw.check.len()));
    }

    let mut total_secs: u64 = 0;
    let mut setup = Vec::with_capacity(raw.setup.len());
    for (index, step) in raw.setup.into_iter().enumerate() {
        let id = setup_id(index);
        check_run(&id, &step.run)?;
        let secs = timeout(&id, step.timeout_secs)?;
        total_secs = add_total(total_secs, secs)?;
        setup.push(Step {
            log_path: setup_log_path(index),
            id,
            kind: "setup".to_string(),
            run: step.run,
            required: true,
            timeout_ms: secs * 1000,
            locks: Vec::new(),
        });
    }

    let mut checks: Vec<Step> = Vec::with_capacity(raw.check.len());
    for check in raw.check {
        check_id(&check.id)?;
        if checks.iter().any(|c| c.id == check.id) {
            return Err(format!("check id {:?} is used more than once", check.id));
        }
        check_kind(&check.id, &check.kind)?;
        check_run(&check.id, &check.run)?;
        check_locks(&check.id, &check.locks)?;
        let secs = timeout(&check.id, check.timeout_secs)?;
        total_secs = add_total(total_secs, secs)?;
        checks.push(Step {
            log_path: check_log_path(&check.id),
            id: check.id,
            kind: check.kind,
            run: check.run,
            required: check.required,
            timeout_ms: secs * 1000,
            locks: check.locks,
        });
    }
    if !checks.iter().any(|c| c.required) {
        return Err("no check is required, so nothing could pass".to_string());
    }

    let runs = match raw.runs {
        Some(r) => {
            check_ref_name("runs.remote", &r.remote)?;
            check_ref_name("runs.branch", &r.branch)?;
            Some(RunsTarget {
                remote: r.remote,
                branch: r.branch,
                full_results: r.full_results,
            })
        }
        None => None,
    };

    let config = Config {
        env_pass,
        cache_dirs,
        setup,
        checks,
        parallel,
        runs,
    };
    assert!(config.checks.len() <= MAX_CHECKS && config.setup.len() <= MAX_SETUP_STEPS);
    Ok(config)
}

pub fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(format!("check id {id:?} must be 1 to {MAX_ID_BYTES} bytes"));
    }
    let bytes = id.as_bytes();
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return Err(format!("check id {id:?} must start with a lowercase letter or digit"));
    }
    if !bytes.iter().all(|&b| is_lower_name_byte(b)) {
        return Err(format!(
            "check id {id:?} may contain only lowercase letters, digits, '-' and '_'"
        ));
    }
    if id.starts_with("setup-") {
        return Err(format!("check id {id:?} must not start with 'setup-'"));
    }
    Ok(())
}

fn is_lower_name_byte(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
}

fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/')
}

fn timeout(id: &str, secs: Option<u64>) -> Result<u64, String> {
    let secs = secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
    if !(1..=MAX_TIMEOUT_SECS).contains(&secs) {
        return Err(format!(
            "{id}: timeout_secs must be 1 to {MAX_TIMEOUT_SECS}, not {secs}"
        ));
    }
    Ok(secs)
}

fn add_total(total: u64, secs: u64) -> Result<u64, String> {
    match total.checked_add(secs) {
        Some(t) if t <= MAX_RUN_SECS => Ok(t),
        _ => Err(format!(
            "all timeouts together exceed the limit of {MAX_RUN_SECS} s"
        )),
    }
}

fn check_kind(id: &str, kind: &str) -> Result<(), String> {
    if kind.is_empty() || kind.len() > MAX_KIND_BYTES {
        return Err(format!("{id}: kind must be 1 to {MAX_KIND_BYTES} bytes"));
    }
    if kind.chars().any(char::is_control) {
        return Err(format!("{id}: kind must not contain control characters"));
    }
    Ok(())
}

fn check_run(id: &str, run: &str) -> Result<(), String> {
    if run.is_empty() || run.len() > MAX_COMMAND_BYTES {
        return Err(format!("{id}: run must be 1 to {MAX_COMMAND_BYTES} bytes"));
    }
    if run.trim().is_empty() {
        return Err(format!("{id}: run must not be only whitespace"));
    }
    if run.contains('\0') {
        return Err(format!("{id}: run must not contain NUL"));
    }
    Ok(())
}

fn check_locks(id: &str, locks: &[String]) -> Result<(), String> {
    if locks.len() > MAX_LOCKS {
        return Err(format!("{id}: {} locks exceed the limit of {MAX_LOCKS}", locks.len()));
    }
    for (i, lock) in locks.iter().enumerate() {
        if lock.is_empty() || lock.len() > MAX_ID_BYTES {
            return Err(format!("{id}: lock {lock:?} must be 1 to {MAX_ID_BYTES} bytes"));
        }
        if !lock.bytes().all(is_lower_name_byte) {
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

fn check_env_pass(names: &[String]) -> Result<(), String> {
    if names.len() > MAX_ENV_PASS {
        return Err(format!(
            "env.pass lists {} names, more than {MAX_ENV_PASS}",
            names.len()
        ));
    }
    for (i, name) in names.iter().enumerate() {
        let bytes = name.as_bytes();
        let valid = !bytes.is_empty()
            && bytes.len() <= MAX_ID_BYTES
            && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
            && bytes.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'_');
        if !valid {
            return Err(format!("env.pass: {name:?} is not a valid variable name"));
        }
        if names[..i].contains(name) {
            return Err(format!("env.pass: {name:?} is listed more than once"));
        }
    }
    Ok(())
}

fn check_cache_dirs(dirs: &[String]) -> Result<(), String> {
    if dirs.len() > MAX_CACHE_DIRS {
        return Err(format!(
            "env.cache_dirs lists {} dirs, more than {MAX_CACHE_DIRS}",
            dirs.len()
        ));
    }
    for (i, dir) in dirs.iter().enumerate() {
        if dir.is_empty() || dir.len() > MAX_ID_BYTES {
            return Err(format!("cache dir {dir:?} must be 1 to {MAX_ID_BYTES} bytes"));
        }
        if !dir.bytes().all(is_path_byte) {
            return Err(format!(
                "cache dir {dir:?} may contain only ASCII letters, digits, '_', '-', '.' and '/'"
            ));
        }
        if dir
            .split('/')
            .any(|seg| matches!(seg, "" | "." | ".." | ".git"))
        {
            return Err(format!(
                "cache dir {dir:?} must be a plain relative path inside the worktree"
            ));
        }
        for earlier in &dirs[..i] {
            if earlier == dir {
                return Err(format!("cache dir {dir:?} is listed more than once"));
            }
            if is_inside(dir, earlier) || is_inside(earlier, dir) {
                return Err(format!("cache dirs {earlier:?} and {dir:?} are nested"));
            }
        }
    }
    Ok(())
}

/// Whether `inner` is strictly below `outer`.
fn is_inside(inner: &str, outer: &str) -> bool {
    inner.len() > outer.len()
        && inner.starts_with(outer)
        && inner.as_bytes()[outer.len()] == b'/'
}

fn check_ref_name(field: &str, name: &str) -> Result<(), String> {
    let bytes = name.as_bytes();
    let valid = !bytes.is_empty()
        && bytes.len() <= MAX_ID_BYTES
        && bytes.iter().all(|&b| is_path_byte(b))
        && !matches!(bytes[0], b'-' | b'/' | b'.')
        && !name.ends_with('/')
        && !name.ends_with('.')
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//");
    if !valid {
        return Err(format!("{field} {name:?} is not a plain remote or branch name"));
    }
    Ok(())
}
