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

pub fn parse(bytes: &[u8]) -> Result<Config, String> {
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(format!(
            "{CONFIG_FILE} is {} bytes, over the limit of {MAX_CONFIG_BYTES}",
            bytes.len()
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("{CONFIG_FILE} is not UTF-8: {e}"))?;
    let raw: raw::File = toml::from_str(text).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;

    if raw.version != 0 {
        return Err(format!("version must be 0, not {}", raw.version));
    }
    let parallel = match raw.parallel {
        None => 1,
        Some(n) if n >= 1 && (n as u64) <= MAX_PARALLEL => n as usize,
        Some(n) => return Err(format!("parallel must be 1 to {MAX_PARALLEL}, not {n}")),
    };

    let env = raw.env.unwrap_or_default();
    let env_pass = env.pass.unwrap_or_default();
    check_env_pass(&env_pass)?;
    let cache_dirs = env.cache_dirs.unwrap_or_default();
    check_cache_dirs(&cache_dirs)?;

    let raw_setup = raw.setup.unwrap_or_default();
    if raw_setup.len() > MAX_SETUP_STEPS {
        return Err(format!(
            "{} setup steps, over the limit of {MAX_SETUP_STEPS}",
            raw_setup.len()
        ));
    }
    let raw_checks = raw.check.unwrap_or_default();
    if raw_checks.is_empty() {
        return Err("at least one [[check]] is needed".to_string());
    }
    if raw_checks.len() > MAX_CHECKS {
        return Err(format!(
            "{} checks, over the limit of {MAX_CHECKS}",
            raw_checks.len()
        ));
    }

    let mut total_secs: u64 = 0;
    let mut setup = Vec::with_capacity(raw_setup.len());
    for (index, step) in raw_setup.into_iter().enumerate() {
        let id = setup_id(index);
        check_run(&id, &step.run)?;
        let secs = timeout_secs(&id, step.timeout_secs)?;
        total_secs += secs;
        setup.push(Step {
            id,
            kind: "setup".to_string(),
            run: step.run,
            required: true,
            timeout_ms: secs * 1000,
            log_path: setup_log_path(index),
            locks: Vec::new(),
        });
    }

    let mut checks: Vec<Step> = Vec::with_capacity(raw_checks.len());
    for check in raw_checks {
        check_id(&check.id)?;
        if checks.iter().any(|c| c.id == check.id) {
            return Err(format!("check id {:?} is used twice", check.id));
        }
        check_kind(&check.id, &check.kind)?;
        check_run(&check.id, &check.run)?;
        let secs = timeout_secs(&check.id, check.timeout_secs)?;
        total_secs += secs;
        let locks = check.locks.unwrap_or_default();
        check_locks(&check.id, &locks)?;
        checks.push(Step {
            log_path: check_log_path(&check.id),
            id: check.id,
            kind: check.kind,
            run: check.run,
            required: check.required,
            timeout_ms: secs * 1000,
            locks,
        });
    }
    if !checks.iter().any(|c| c.required) {
        return Err("no check is required, so nothing could pass".to_string());
    }
    if total_secs > MAX_RUN_SECS {
        return Err(format!(
            "timeouts add up to {total_secs} s, over the limit of {MAX_RUN_SECS} s"
        ));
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
        env_pass,
        cache_dirs,
        setup,
        checks,
        parallel,
        runs,
    })
}

pub fn check_id(id: &str) -> Result<(), String> {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_ID_BYTES {
        return Err(format!("check id {id:?} must be 1 to {MAX_ID_BYTES} bytes"));
    }
    if !bytes
        .iter()
        .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "check id {id:?} may hold only lowercase letters, digits, '-' and '_'"
        ));
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return Err(format!("check id {id:?} must start with a letter or digit"));
    }
    if id.starts_with("setup-") {
        return Err(format!(
            "check id {id:?} must not start with 'setup-', which names setup steps"
        ));
    }
    Ok(())
}

/// The file's shape as written. Every table rejects unknown keys and every
/// field has its exact TOML type.
mod raw {
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct File {
        pub version: i64,
        pub parallel: Option<i64>,
        pub env: Option<Env>,
        pub setup: Option<Vec<Setup>>,
        pub check: Option<Vec<Check>>,
        pub runs: Option<Runs>,
    }

    #[derive(Deserialize, Default)]
    #[serde(deny_unknown_fields)]
    pub struct Env {
        pub pass: Option<Vec<String>>,
        pub cache_dirs: Option<Vec<String>>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Setup {
        pub run: String,
        pub timeout_secs: Option<i64>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Check {
        pub id: String,
        pub kind: String,
        pub run: String,
        pub required: bool,
        pub timeout_secs: Option<i64>,
        pub locks: Option<Vec<String>>,
    }

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    pub struct Runs {
        pub remote: String,
        pub branch: String,
        pub full_results: bool,
    }
}

fn timeout_secs(id: &str, secs: Option<i64>) -> Result<u64, String> {
    match secs {
        None => Ok(DEFAULT_TIMEOUT_SECS),
        Some(n) if n >= 1 && (n as u64) <= MAX_TIMEOUT_SECS => Ok(n as u64),
        Some(n) => Err(format!(
            "{id}: timeout_secs must be 1 to {MAX_TIMEOUT_SECS}, not {n}"
        )),
    }
}

fn check_kind(id: &str, kind: &str) -> Result<(), String> {
    if kind.is_empty() || kind.len() > MAX_KIND_BYTES {
        return Err(format!("{id}: kind must be 1 to {MAX_KIND_BYTES} bytes"));
    }
    if kind.chars().any(char::is_control) {
        return Err(format!("{id}: kind must not hold control characters"));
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
        return Err(format!("{id}: run must not hold NUL"));
    }
    Ok(())
}

fn check_locks(id: &str, locks: &[String]) -> Result<(), String> {
    if locks.len() > MAX_LOCKS {
        return Err(format!(
            "{id}: {} locks, over the limit of {MAX_LOCKS}",
            locks.len()
        ));
    }
    for (i, lock) in locks.iter().enumerate() {
        let ok = !lock.is_empty()
            && lock.len() <= MAX_ID_BYTES
            && lock
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
        if !ok {
            return Err(format!(
                "{id}: lock {lock:?} must be 1 to {MAX_ID_BYTES} bytes of lowercase letters, digits, '-' and '_'"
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
            "env.pass lists {} names, over the limit of {MAX_ENV_PASS}",
            names.len()
        ));
    }
    for (i, name) in names.iter().enumerate() {
        let b = name.as_bytes();
        let ok = !b.is_empty()
            && b.len() <= MAX_ID_BYTES
            && (b[0].is_ascii_alphabetic() || b[0] == b'_')
            && b.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_');
        if !ok {
            return Err(format!("env.pass: {name:?} is not a valid variable name"));
        }
        if names[..i].contains(name) {
            return Err(format!("env.pass: {name:?} is listed twice"));
        }
    }
    Ok(())
}

fn is_plain_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.' || b == b'/'
}

fn check_cache_dirs(dirs: &[String]) -> Result<(), String> {
    if dirs.len() > MAX_CACHE_DIRS {
        return Err(format!(
            "env.cache_dirs lists {} dirs, over the limit of {MAX_CACHE_DIRS}",
            dirs.len()
        ));
    }
    for (i, dir) in dirs.iter().enumerate() {
        if dir.is_empty() || dir.len() > MAX_ID_BYTES || !dir.bytes().all(is_plain_byte) {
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
        for earlier in &dirs[..i] {
            if earlier == dir {
                return Err(format!("env.cache_dirs: {dir:?} is listed twice"));
            }
            if is_inside(dir, earlier) || is_inside(earlier, dir) {
                return Err(format!(
                    "env.cache_dirs: {dir:?} and {earlier:?} are nested"
                ));
            }
        }
    }
    Ok(())
}

/// Whether `inner` lies strictly below `outer`.
fn is_inside(inner: &str, outer: &str) -> bool {
    inner
        .strip_prefix(outer)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn check_ref_name(field: &str, name: &str) -> Result<(), String> {
    let ok = !name.is_empty()
        && name.len() <= MAX_ID_BYTES
        && name.bytes().all(is_plain_byte)
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//");
    if ok {
        Ok(())
    } else {
        Err(format!("{field}: {name:?} is not a plain git name"))
    }
}
