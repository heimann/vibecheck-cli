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

use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    version: i64,
    #[serde(default)]
    parallel: Option<i64>,
    #[serde(default)]
    env: Option<RawEnv>,
    #[serde(default)]
    cache_dirs: Option<Vec<String>>,
    #[serde(default)]
    setup: Option<Vec<RawSetup>>,
    #[serde(default, alias = "checks")]
    check: Option<Vec<RawCheck>>,
    #[serde(default)]
    runs: Option<RawRuns>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnv {
    #[serde(default)]
    pass: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSetup {
    run: String,
    #[serde(default)]
    timeout_secs: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCheck {
    id: String,
    kind: String,
    run: String,
    required: bool,
    #[serde(default)]
    timeout_secs: Option<i64>,
    #[serde(default)]
    locks: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRuns {
    remote: String,
    branch: String,
    full_results: bool,
}

/// `index` is zero-based; ids are one-based: `setup_id(0) == "setup-1"`.
pub fn setup_id(index: usize) -> String {
    format!("setup-{}", index + 1)
}

/// `index` is zero-based; `setup_log_path(0) == "logs/setup/1.log"`.
pub fn setup_log_path(index: usize) -> String {
    format!("logs/setup/{}.log", index + 1)
}

pub fn check_log_path(id: &str) -> String {
    format!("logs/{id}.log")
}

pub fn parse(bytes: &[u8]) -> Result<Config, String> {
    let len = u64::try_from(bytes.len()).map_err(|_| "config file too large".to_string())?;
    if len > MAX_CONFIG_BYTES {
        return Err(format!(
            "{CONFIG_FILE} is {len} bytes; the limit is {MAX_CONFIG_BYTES}"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|e| format!("{CONFIG_FILE} is not UTF-8: {e}"))?;
    let raw: RawConfig = toml::from_str(text).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;

    if raw.version != 0 {
        return Err(format!("version must be 0, not {}", raw.version));
    }

    let parallel = match raw.parallel {
        None => 1,
        Some(p) => {
            if p < 1 || p > MAX_PARALLEL as i64 {
                return Err(format!("parallel must be 1 to {MAX_PARALLEL}, not {p}"));
            }
            p as usize
        }
    };

    let env_pass = raw.env.and_then(|e| e.pass).unwrap_or_default();
    check_env_pass(&env_pass)?;

    let cache_dirs = raw.cache_dirs.unwrap_or_default();
    check_cache_dirs(&cache_dirs)?;

    let raw_setup = raw.setup.unwrap_or_default();
    if raw_setup.len() > MAX_SETUP_STEPS {
        return Err(format!(
            "{} setup steps; the limit is {MAX_SETUP_STEPS}",
            raw_setup.len()
        ));
    }
    let raw_checks = raw.check.unwrap_or_default();
    if raw_checks.is_empty() {
        return Err("at least one check is needed".to_string());
    }
    if raw_checks.len() > MAX_CHECKS {
        return Err(format!(
            "{} checks; the limit is {MAX_CHECKS}",
            raw_checks.len()
        ));
    }

    let mut total_secs: u64 = 0;
    let mut setup = Vec::with_capacity(raw_setup.len());
    for (index, s) in raw_setup.into_iter().enumerate() {
        let id = setup_id(index);
        check_run(&s.run).map_err(|e| format!("{id}: {e}"))?;
        let secs = timeout_secs(s.timeout_secs).map_err(|e| format!("{id}: {e}"))?;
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

    let mut ids = BTreeSet::new();
    let mut checks = Vec::with_capacity(raw_checks.len());
    for c in raw_checks {
        check_id(&c.id)?;
        if !ids.insert(c.id.clone()) {
            return Err(format!("check id {:?} is used more than once", c.id));
        }
        let id = &c.id;
        check_kind(&c.kind).map_err(|e| format!("check {id}: {e}"))?;
        check_run(&c.run).map_err(|e| format!("check {id}: {e}"))?;
        let secs = timeout_secs(c.timeout_secs).map_err(|e| format!("check {id}: {e}"))?;
        total_secs += secs;
        let locks = c.locks.unwrap_or_default();
        check_locks(&locks).map_err(|e| format!("check {id}: {e}"))?;
        checks.push(Step {
            log_path: check_log_path(id),
            id: c.id,
            kind: c.kind,
            run: c.run,
            required: c.required,
            timeout_ms: secs * 1000,
            locks,
        });
    }
    if !checks.iter().any(|c| c.required) {
        return Err("no check is required, so nothing could pass".to_string());
    }
    if total_secs > MAX_RUN_SECS {
        return Err(format!(
            "timeouts add up to {total_secs} s; the limit is {MAX_RUN_SECS} s"
        ));
    }

    let runs = match raw.runs {
        None => None,
        Some(r) => {
            check_ref_name(&r.remote).map_err(|e| format!("runs.remote: {e}"))?;
            check_ref_name(&r.branch).map_err(|e| format!("runs.branch: {e}"))?;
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
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(format!("check id {id:?} must be 1 to {MAX_ID_BYTES} bytes"));
    }
    if !id
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "check id {id:?} may hold only lowercase letters, digits, '-' and '_'"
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

fn timeout_secs(value: Option<i64>) -> Result<u64, String> {
    match value {
        None => Ok(DEFAULT_TIMEOUT_SECS),
        Some(t) if t >= 1 && t <= MAX_TIMEOUT_SECS as i64 => Ok(t as u64),
        Some(t) => Err(format!(
            "timeout_secs must be 1 to {MAX_TIMEOUT_SECS}, not {t}"
        )),
    }
}

fn check_run(run: &str) -> Result<(), String> {
    if run.is_empty() || run.len() > MAX_COMMAND_BYTES {
        return Err(format!("run must be 1 to {MAX_COMMAND_BYTES} bytes"));
    }
    if run.trim().is_empty() {
        return Err("run must not be only whitespace".to_string());
    }
    if run.contains('\0') {
        return Err("run must not contain NUL".to_string());
    }
    Ok(())
}

fn check_kind(kind: &str) -> Result<(), String> {
    if kind.is_empty() || kind.len() > MAX_KIND_BYTES {
        return Err(format!("kind must be 1 to {MAX_KIND_BYTES} bytes"));
    }
    if kind.chars().any(char::is_control) {
        return Err(format!("kind {kind:?} must not contain control characters"));
    }
    Ok(())
}

fn check_locks(locks: &[String]) -> Result<(), String> {
    if locks.len() > MAX_LOCKS {
        return Err(format!("{} locks; the limit is {MAX_LOCKS}", locks.len()));
    }
    let mut seen = BTreeSet::new();
    for lock in locks {
        if lock.is_empty() || lock.len() > MAX_ID_BYTES {
            return Err(format!("lock {lock:?} must be 1 to {MAX_ID_BYTES} bytes"));
        }
        if !lock
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(format!(
                "lock {lock:?} may hold only lowercase letters, digits, '-' and '_'"
            ));
        }
        if !seen.insert(lock.as_str()) {
            return Err(format!("lock {lock:?} is listed more than once"));
        }
    }
    Ok(())
}

fn check_env_pass(names: &[String]) -> Result<(), String> {
    if names.len() > MAX_ENV_PASS {
        return Err(format!(
            "env.pass lists {} names; the limit is {MAX_ENV_PASS}",
            names.len()
        ));
    }
    let mut seen = BTreeSet::new();
    for name in names {
        let b = name.as_bytes();
        let ok = !b.is_empty()
            && b.len() <= MAX_ID_BYTES
            && (b[0].is_ascii_alphabetic() || b[0] == b'_')
            && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_');
        if !ok {
            return Err(format!("env.pass: {name:?} is not a valid variable name"));
        }
        if !seen.insert(name.as_str()) {
            return Err(format!("env.pass: {name:?} is listed more than once"));
        }
    }
    Ok(())
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/')
}

fn check_cache_dirs(dirs: &[String]) -> Result<(), String> {
    if dirs.len() > MAX_CACHE_DIRS {
        return Err(format!(
            "cache_dirs lists {} dirs; the limit is {MAX_CACHE_DIRS}",
            dirs.len()
        ));
    }
    for dir in dirs {
        if dir.is_empty() || dir.len() > MAX_ID_BYTES {
            return Err(format!("cache dir {dir:?} must be 1 to {MAX_ID_BYTES} bytes"));
        }
        if !dir.bytes().all(is_name_byte) {
            return Err(format!(
                "cache dir {dir:?} may hold only ASCII letters, digits, '_', '-', '.' and '/'"
            ));
        }
        if dir
            .split('/')
            .any(|s| s.is_empty() || s == "." || s == ".." || s == ".git")
        {
            return Err(format!(
                "cache dir {dir:?} must be a plain relative path inside the worktree"
            ));
        }
    }
    for (i, a) in dirs.iter().enumerate() {
        for b in &dirs[i + 1..] {
            if a == b {
                return Err(format!("cache dir {a:?} is listed more than once"));
            }
            let nested = |outer: &str, inner: &str| {
                inner.len() > outer.len()
                    && inner.starts_with(outer)
                    && inner.as_bytes()[outer.len()] == b'/'
            };
            if nested(a, b) || nested(b, a) {
                return Err(format!("cache dirs {a:?} and {b:?} are nested"));
            }
        }
    }
    Ok(())
}

fn check_ref_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_ID_BYTES {
        return Err(format!("{name:?} must be 1 to {MAX_ID_BYTES} bytes"));
    }
    if !name.bytes().all(is_name_byte) {
        return Err(format!(
            "{name:?} may hold only ASCII letters, digits, '_', '-', '.' and '/'"
        ));
    }
    if name.starts_with(['-', '/', '.']) {
        return Err(format!("{name:?} must not start with '-', '/' or '.'"));
    }
    if name.ends_with('/') || name.ends_with('.') || name.ends_with(".lock") {
        return Err(format!("{name:?} must not end with '/', '.' or '.lock'"));
    }
    if name.contains("..") || name.contains("//") {
        return Err(format!("{name:?} must not contain '..' or '//'"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
version = 0
parallel = 2
cache_dirs = ["target", "node_modules"]

[env]
pass = ["HOME", "PATH", "CARGO_HOME"]

[[setup]]
run = "cargo fetch"

[[setup]]
run = "npm ci"
timeout_secs = 600

[[check]]
id = "fmt"
kind = "format"
run = "cargo fmt --check"
required = true

[[check]]
id = "test"
kind = "test"
run = "cargo test"
required = false
timeout_secs = 1200
locks = ["db"]

[runs]
remote = "origin"
branch = "vibecheck/runs"
full_results = false
"#;

    fn with(extra_check: &str) -> String {
        format!(
            "version = 0\n[[check]]\nid = \"a\"\nkind = \"k\"\nrun = \"x\"\nrequired = true\n{extra_check}"
        )
    }

    #[test]
    fn example() {
        let c = parse(EXAMPLE.as_bytes()).unwrap();
        assert_eq!(c.env_pass, ["HOME", "PATH", "CARGO_HOME"]);
        assert_eq!(c.parallel, 2);
        assert_eq!(c.setup[0].id, "setup-1");
        assert_eq!(c.setup[1].log_path, "logs/setup/2.log");
        assert_eq!(c.setup[0].timeout_ms, 900_000);
        assert_eq!(c.setup[0].kind, "setup");
        assert!(c.setup[0].required);
        assert_eq!(c.checks[0].id, "fmt");
        assert_eq!(c.checks[0].timeout_ms, 900_000);
        assert_eq!(c.checks[0].log_path, "logs/fmt.log");
        assert!(!c.checks[1].required);
        assert_eq!(c.steps().count(), 4);
        assert!(!c.runs.unwrap().full_results);
    }

    #[test]
    fn rejects() {
        assert!(parse(with("").as_bytes()).is_ok());
        for bad in [
            "requird = true",
            "timeout_secs = 0",
            "timeout_secs = 3601",
            "locks = [\"A\"]",
            "locks = [\"a\", \"a\"]",
            "locks = [\"\"]",
            "[[check]]\nid = \"a\"\nkind = \"k\"\nrun = \"x\"\nrequired = true",
            "[[check]]\nid = \"../x\"\nkind = \"k\"\nrun = \"x\"\nrequired = true",
            "[[check]]\nid = \"setup-1\"\nkind = \"k\"\nrun = \"x\"\nrequired = true",
            "[[check]]\nid = \"b\"\nkind = \"k\"\nrun = \"x\"",
            "[[check]]\nid = \"b\"\nkind = \"k\"\nrun = \"  \"\nrequired = true",
            "[[check]]\nid = \"b\"\nkind = \"k\\u0001\"\nrun = \"x\"\nrequired = true",
            "[[setup]]\nrun = \"x\"\nkind = \"y\"",
            "[runs]\nremote = \"origin\"\nbranch = \"main\"",
            "[runs]\nremote = \"origin\"\nbranch = \"a..b\"\nfull_results = true",
            "[runs]\nremote = \"origin\"\nbranch = \"x.lock\"\nfull_results = true",
        ] {
            assert!(parse(with(bad).as_bytes()).is_err(), "{bad}");
        }
        for top in [
            "version = 1",
            "version = \"0\"",
            "parallel = 2.0",
            "parallel = 0",
            "parallel = 17",
            "cache_dirs = [\"../target\"]",
            "cache_dirs = [\"a\", \"a/b\"]",
            "cache_dirs = [\"a/b\", \"a\"]",
            "cache_dirs = [\".git\"]",
            "cache_dirs = [\"a//b\"]",
            "env = { pass = [\"1A\"] }",
            "env = { pass = [\"A\", \"A\"] }",
        ] {
            let src = with("").replacen("version = 0\n", &format!("{top}\nversion = 0\n"), 1);
            let src = if top.starts_with("version") {
                with("").replacen("version = 0", top, 1)
            } else {
                src
            };
            assert!(parse(src.as_bytes()).is_err(), "{top}");
        }
        assert!(parse(with("").replace("true", "false").as_bytes()).is_err());
        assert!(parse(with("").replace("true", "\"true\"").as_bytes()).is_err());
        assert!(parse(&[0xff, 0xfe]).is_err());
        let big = format!("{}\n#{}", with(""), "x".repeat(65 * 1024));
        assert!(parse(big.as_bytes()).is_err());
        let many: String = (0..3)
            .map(|i| format!("[[check]]\nid = \"c{i}\"\nkind = \"k\"\nrun = \"x\"\nrequired = true\ntimeout_secs = 3000\n"))
            .collect();
        assert!(parse(format!("version = 0\n{many}").as_bytes()).is_err());
    }
}
