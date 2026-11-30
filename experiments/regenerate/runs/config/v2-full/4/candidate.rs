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
    version: u64,
    parallel: Option<u64>,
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
    full_results: bool,
}

pub fn parse(bytes: &[u8]) -> Result<Config, String> {
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(format!(
            "{CONFIG_FILE}: {} bytes is over the limit of {MAX_CONFIG_BYTES}",
            bytes.len()
        ));
    }
    let text =
        std::str::from_utf8(bytes).map_err(|e| format!("{CONFIG_FILE}: not UTF-8: {e}"))?;
    let raw: RawConfig = toml::from_str(text).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;

    if raw.version != 0 {
        return Err(format!("version must be 0, not {}", raw.version));
    }
    let parallel = raw.parallel.unwrap_or(1);
    if !(1..=MAX_PARALLEL).contains(&parallel) {
        return Err(format!("parallel must be 1 to {MAX_PARALLEL}, not {parallel}"));
    }

    check_env_pass(&raw.env.pass)?;
    check_cache_dirs(&raw.env.cache_dirs)?;

    if raw.setup.len() > MAX_SETUP_STEPS {
        return Err(format!(
            "{} setup steps; at most {MAX_SETUP_STEPS} are allowed",
            raw.setup.len()
        ));
    }
    if raw.check.is_empty() || raw.check.len() > MAX_CHECKS {
        return Err(format!(
            "{} checks; 1 to {MAX_CHECKS} are required",
            raw.check.len()
        ));
    }

    let mut total_secs: u64 = 0;
    let mut setup = Vec::with_capacity(raw.setup.len());
    for (index, s) in raw.setup.into_iter().enumerate() {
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
        if checks.iter().any(|s| s.id == c.id) {
            return Err(format!("check id {:?} is used more than once", c.id));
        }
        check_kind(&c.id, &c.kind)?;
        check_run(&c.id, &c.run)?;
        let secs = check_timeout(&c.id, c.timeout_secs)?;
        total_secs += secs;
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

    if total_secs > MAX_RUN_SECS {
        return Err(format!(
            "timeouts add up to {total_secs} s; at most {MAX_RUN_SECS} s are allowed"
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

    let config = Config {
        env_pass: raw.env.pass,
        cache_dirs: raw.env.cache_dirs,
        setup,
        checks,
        parallel: parallel as usize,
        runs,
    };
    assert!(config.steps().count() <= MAX_SETUP_STEPS + MAX_CHECKS);
    Ok(config)
}

pub fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(format!("check id {id:?} must be 1 to {MAX_ID_BYTES} bytes"));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "check id {id:?} may contain only lowercase letters, digits, '-' and '_'"
        ));
    }
    let first = id.as_bytes()[0];
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
        return Err(format!("check id {id:?} must start with a letter or digit"));
    }
    if id.starts_with("setup-") {
        return Err(format!("check id {id:?} must not start with 'setup-'"));
    }
    Ok(())
}

fn check_timeout(id: &str, secs: Option<u64>) -> Result<u64, String> {
    let secs = secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
    if !(1..=MAX_TIMEOUT_SECS).contains(&secs) {
        return Err(format!(
            "{id}: timeout_secs must be 1 to {MAX_TIMEOUT_SECS}, not {secs}"
        ));
    }
    Ok(secs)
}

fn check_run(id: &str, run: &str) -> Result<(), String> {
    if run.is_empty() || run.len() > MAX_COMMAND_BYTES {
        return Err(format!("{id}: run must be 1 to {MAX_COMMAND_BYTES} bytes"));
    }
    if run.trim().is_empty() {
        return Err(format!("{id}: run is only whitespace"));
    }
    if run.contains('\0') {
        return Err(format!("{id}: run contains a NUL byte"));
    }
    Ok(())
}

fn check_kind(id: &str, kind: &str) -> Result<(), String> {
    if kind.is_empty() || kind.len() > MAX_KIND_BYTES {
        return Err(format!("{id}: kind must be 1 to {MAX_KIND_BYTES} bytes"));
    }
    if kind.chars().any(char::is_control) {
        return Err(format!("{id}: kind {kind:?} contains a control character"));
    }
    Ok(())
}

fn check_locks(id: &str, locks: &[String]) -> Result<(), String> {
    if locks.len() > MAX_LOCKS {
        return Err(format!("{id}: {} locks; at most {MAX_LOCKS}", locks.len()));
    }
    for (i, lock) in locks.iter().enumerate() {
        let ok = !lock.is_empty()
            && lock.len() <= MAX_ID_BYTES
            && lock
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if !ok {
            return Err(format!(
                "{id}: lock {lock:?} must be 1 to {MAX_ID_BYTES} lowercase letters, digits, '-' or '_'"
            ));
        }
        if locks[..i].contains(lock) {
            return Err(format!("{id}: lock {lock:?} is listed twice"));
        }
    }
    Ok(())
}

fn check_env_pass(names: &[String]) -> Result<(), String> {
    if names.len() > MAX_ENV_PASS {
        return Err(format!(
            "env.pass lists {} names; at most {MAX_ENV_PASS}",
            names.len()
        ));
    }
    for (i, name) in names.iter().enumerate() {
        let b = name.as_bytes();
        let ok = !b.is_empty()
            && b.len() <= MAX_ID_BYTES
            && (b[0].is_ascii_alphabetic() || b[0] == b'_')
            && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_');
        if !ok {
            return Err(format!("env.pass: {name:?} is not a valid variable name"));
        }
        if names[..i].contains(name) {
            return Err(format!("env.pass: {name:?} is listed twice"));
        }
    }
    Ok(())
}

fn plain_path_bytes(s: &str) -> bool {
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/'))
}

fn check_cache_dirs(dirs: &[String]) -> Result<(), String> {
    if dirs.len() > MAX_CACHE_DIRS {
        return Err(format!(
            "env.cache_dirs lists {} dirs; at most {MAX_CACHE_DIRS}",
            dirs.len()
        ));
    }
    for (i, dir) in dirs.iter().enumerate() {
        if dir.is_empty() || dir.len() > MAX_ID_BYTES || !plain_path_bytes(dir) {
            return Err(format!(
                "env.cache_dirs: {dir:?} must be 1 to {MAX_ID_BYTES} bytes of letters, digits, '_', '-', '.' and '/'"
            ));
        }
        if dir
            .split('/')
            .any(|seg| matches!(seg, "" | "." | ".." | ".git"))
        {
            return Err(format!(
                "env.cache_dirs: {dir:?} must be a plain relative path inside the worktree"
            ));
        }
        for other in &dirs[..i] {
            if other == dir {
                return Err(format!("env.cache_dirs: {dir:?} is listed twice"));
            }
            if is_inside(dir, other) || is_inside(other, dir) {
                return Err(format!(
                    "env.cache_dirs: {dir:?} and {other:?} are nested"
                ));
            }
        }
    }
    Ok(())
}

/// Whether `inner` is strictly inside `outer`.
fn is_inside(inner: &str, outer: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn check_ref_name(field: &str, name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && plain_path_bytes(name)
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//");
    if !ok {
        return Err(format!("{field}: {name:?} is not a plain remote or branch name"));
    }
    Ok(())
}
