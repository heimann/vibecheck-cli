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
    format!("setup-{}", index + 1)
}

/// Log of the setup step at zero-based position `index`: `logs/setup/1.log`, ...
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
    #[serde(default)]
    parallel: Option<u64>,
    #[serde(default)]
    cache_dirs: Vec<String>,
    #[serde(default)]
    env: Option<RawEnv>,
    #[serde(default)]
    setup: Vec<RawSetup>,
    #[serde(default, alias = "checks")]
    check: Vec<RawCheck>,
    #[serde(default)]
    runs: Option<RawRuns>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawEnv {
    #[serde(default)]
    pass: Vec<String>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSetup {
    run: String,
    #[serde(default)]
    timeout_secs: Option<u64>,
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCheck {
    id: String,
    kind: String,
    run: String,
    required: bool,
    #[serde(default)]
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
            "{CONFIG_FILE} is {} bytes, more than the limit of {MAX_CONFIG_BYTES}",
            bytes.len()
        ));
    }
    let text =
        std::str::from_utf8(bytes).map_err(|e| format!("{CONFIG_FILE} is not UTF-8: {e}"))?;
    let raw: RawConfig =
        toml::from_str(text).map_err(|e| format!("{CONFIG_FILE} is invalid: {e}"))?;

    if raw.version != 0 {
        return Err(format!("version must be 0, not {}", raw.version));
    }

    let parallel = raw.parallel.unwrap_or(1);
    if !(1..=MAX_PARALLEL).contains(&parallel) {
        return Err(format!("parallel must be 1 to {MAX_PARALLEL}, not {parallel}"));
    }
    let parallel = usize::try_from(parallel).map_err(|_| "parallel is too large".to_string())?;

    let env_pass = raw.env.map(|e| e.pass).unwrap_or_default();
    check_env_pass(&env_pass)?;
    check_cache_dirs(&raw.cache_dirs)?;

    if raw.setup.len() > MAX_SETUP_STEPS {
        return Err(format!(
            "{} setup steps, more than the limit of {MAX_SETUP_STEPS}",
            raw.setup.len()
        ));
    }
    if raw.check.is_empty() {
        return Err("at least one check is needed".to_string());
    }
    if raw.check.len() > MAX_CHECKS {
        return Err(format!(
            "{} checks, more than the limit of {MAX_CHECKS}",
            raw.check.len()
        ));
    }

    let mut total_secs: u64 = 0;
    let mut setup = Vec::with_capacity(raw.setup.len());
    for (index, s) in raw.setup.into_iter().enumerate() {
        let id = setup_id(index);
        check_run(&id, &s.run)?;
        let secs = timeout(&id, s.timeout_secs)?;
        total_secs = total_secs.saturating_add(secs);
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
        if checks.iter().any(|other| other.id == c.id) {
            return Err(format!("check id {:?} is used more than once", c.id));
        }
        check_kind(&c.id, &c.kind)?;
        check_run(&c.id, &c.run)?;
        let secs = timeout(&c.id, c.timeout_secs)?;
        total_secs = total_secs.saturating_add(secs);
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
    if !checks.iter().any(|c| c.required) {
        return Err("no check is required, so nothing could pass".to_string());
    }
    if total_secs > MAX_RUN_SECS {
        return Err(format!(
            "timeouts add up to {total_secs} s, more than the limit of {MAX_RUN_SECS} s"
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
        cache_dirs: raw.cache_dirs,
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
        return Err(format!(
            "check id {id:?} must not start with 'setup-', which names setup steps"
        ));
    }
    Ok(())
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

fn check_run(id: &str, run: &str) -> Result<(), String> {
    if run.is_empty() || run.len() > MAX_COMMAND_BYTES {
        return Err(format!("{id}: run must be 1 to {MAX_COMMAND_BYTES} bytes"));
    }
    if run.trim().is_empty() {
        return Err(format!("{id}: run is only whitespace"));
    }
    if run.contains('\0') {
        return Err(format!("{id}: run contains NUL"));
    }
    Ok(())
}

fn check_kind(id: &str, kind: &str) -> Result<(), String> {
    if kind.is_empty() || kind.len() > MAX_KIND_BYTES {
        return Err(format!("{id}: kind must be 1 to {MAX_KIND_BYTES} bytes"));
    }
    if kind.chars().any(char::is_control) {
        return Err(format!("{id}: kind contains a control character"));
    }
    Ok(())
}

fn check_locks(id: &str, locks: &[String]) -> Result<(), String> {
    if locks.len() > MAX_LOCKS {
        return Err(format!(
            "{id}: {} locks, more than the limit of {MAX_LOCKS}",
            locks.len()
        ));
    }
    for (i, lock) in locks.iter().enumerate() {
        if lock.is_empty() || lock.len() > MAX_ID_BYTES {
            return Err(format!("{id}: lock {lock:?} must be 1 to {MAX_ID_BYTES} bytes"));
        }
        if !lock
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        {
            return Err(format!(
                "{id}: lock {lock:?} may hold only lowercase letters, digits, '-' and '_'"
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
            "env.pass lists {} names, more than the limit of {MAX_ENV_PASS}",
            names.len()
        ));
    }
    for (i, name) in names.iter().enumerate() {
        if name.is_empty() || name.len() > MAX_ID_BYTES {
            return Err(format!("env.pass: {name:?} must be 1 to {MAX_ID_BYTES} bytes"));
        }
        let bytes = name.as_bytes();
        let first_ok = bytes[0].is_ascii_alphabetic() || bytes[0] == b'_';
        let rest_ok = bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'_');
        if !(first_ok && rest_ok) {
            return Err(format!("env.pass: {name:?} is not a variable name"));
        }
        if names[..i].contains(name) {
            return Err(format!("env.pass: {name:?} is listed more than once"));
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
            "cache_dirs lists {} dirs, more than the limit of {MAX_CACHE_DIRS}",
            dirs.len()
        ));
    }
    for (i, dir) in dirs.iter().enumerate() {
        if dir.is_empty() || dir.len() > MAX_ID_BYTES {
            return Err(format!("cache_dirs: {dir:?} must be 1 to {MAX_ID_BYTES} bytes"));
        }
        if !plain_path_bytes(dir) {
            return Err(format!(
                "cache_dirs: {dir:?} may hold only ASCII letters, digits, '_', '-', '.' and '/'"
            ));
        }
        if dir
            .split('/')
            .any(|seg| matches!(seg, "" | "." | ".." | ".git"))
        {
            return Err(format!(
                "cache_dirs: {dir:?} must be a plain relative path inside the worktree"
            ));
        }
        for other in &dirs[..i] {
            if other == dir {
                return Err(format!("cache_dirs: {dir:?} is listed more than once"));
            }
            if is_inside(dir, other) || is_inside(other, dir) {
                return Err(format!("cache_dirs: {dir:?} and {other:?} are nested"));
            }
        }
    }
    Ok(())
}

/// Whether `inner` is strictly inside `outer`.
fn is_inside(inner: &str, outer: &str) -> bool {
    inner.len() > outer.len()
        && inner.starts_with(outer)
        && inner.as_bytes()[outer.len()] == b'/'
}

fn check_git_name(what: &str, name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > MAX_ID_BYTES {
        return Err(format!("{what} {name:?} must be 1 to {MAX_ID_BYTES} bytes"));
    }
    if !plain_path_bytes(name) {
        return Err(format!(
            "{what} {name:?} may hold only ASCII letters, digits, '_', '-', '.' and '/'"
        ));
    }
    if name.starts_with(['-', '/', '.']) {
        return Err(format!("{what} {name:?} must not start with '-', '/' or '.'"));
    }
    if name.ends_with(['/', '.']) || name.ends_with(".lock") {
        return Err(format!(
            "{what} {name:?} must not end with '/', '.' or '.lock'"
        ));
    }
    if name.contains("..") || name.contains("//") {
        return Err(format!("{what} {name:?} must not contain '..' or '//'"));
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
pass = ["PATH", "HOME", "CARGO_HOME"]

[[setup]]
run = "cargo fetch"

[[setup]]
run = "npm ci"
timeout_secs = 300

[[check]]
id = "fmt"
kind = "fmt"
run = "cargo fmt --check"
required = true
timeout_secs = 60

[[check]]
id = "test"
kind = "test"
run = "cargo test"
required = false
locks = ["cargo"]

[runs]
remote = "origin"
branch = "vibecheck/runs"
full_results = false
"#;

    fn with(extra_check: &str) -> String {
        format!(
            "version = 0\n[[check]]\nid = \"a\"\nkind = \"k\"\nrun = \"r\"\nrequired = true\n{extra_check}"
        )
    }

    #[test]
    fn example() {
        let c = parse(EXAMPLE.as_bytes()).unwrap();
        assert_eq!(c.env_pass, ["PATH", "HOME", "CARGO_HOME"]);
        assert_eq!(c.parallel, 2);
        assert_eq!(c.setup[0].id, "setup-1");
        assert_eq!(c.setup[1].id, "setup-2");
        assert_eq!(c.setup[1].log_path, "logs/setup/2.log");
        assert_eq!(c.setup[0].timeout_ms, 900_000);
        assert_eq!(c.setup[0].kind, "setup");
        assert!(c.setup[0].required);
        assert_eq!(c.checks[0].id, "fmt");
        assert!(c.checks[0].required);
        assert!(!c.checks[1].required);
        assert_eq!(c.checks[1].timeout_ms, 900_000);
        assert_eq!(c.checks[1].log_path, "logs/test.log");
        assert_eq!(c.checks[1].locks, ["cargo"]);
        assert!(!c.runs.as_ref().unwrap().full_results);
        assert_eq!(c.steps().count(), 4);
    }

    #[test]
    fn rejects() {
        let bad = [
            "version = 1\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n".to_string(),
            "version = \"0\"\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n"
                .to_string(),
            "version = 0\nparallel = 2.0\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n"
                .to_string(),
            "version = 0\nparallel = 0\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n"
                .to_string(),
            "version = 0\nparallel = 17\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n"
                .to_string(),
            "version = 0\ncache_dirs = [\"../target\"]\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n"
                .to_string(),
            "version = 0\ncache_dirs = [\"a/b\", \"a\"]\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n"
                .to_string(),
            "version = 0\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequird=true\n".to_string(),
            "version = 0\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=false\n".to_string(),
            "version = 0\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=\"true\"\n"
                .to_string(),
            "version = 0\n[[check]]\nid=\"../x\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n".to_string(),
            "version = 0\n[[check]]\nid=\"setup-1\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n"
                .to_string(),
            "version = 0\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"  \"\nrequired=true\n".to_string(),
            "version = 0\n[[setup]]\nrun=\"x\"\nid=\"y\"\n[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n"
                .to_string(),
            "version = 0\n".to_string(),
            with("timeout_secs = 0\n"),
            with("timeout_secs = 3601\n"),
            with("locks = [\"x\", \"x\"]\n"),
            with("locks = [\"\"]\n"),
            with("locks = [\"A\"]\n"),
            with("[[check]]\nid=\"a\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\n"),
            with("[runs]\nremote=\"origin\"\nbranch=\"main\"\n"),
            with("[runs]\nremote=\"origin\"\nbranch=\"main.lock\"\nfull_results=true\n"),
            with("[runs]\nremote=\"-o\"\nbranch=\"main\"\nfull_results=true\n"),
            with("[runs]\nremote=\"o\"\nbranch=\"a//b\"\nfull_results=true\n"),
            with("[runs]\nremote=\"o\"\nbranch=\"b\"\nfull_results=true\nx=1\n"),
            with("[env]\npass = [\"1A\"]\n"),
            with("[env]\npass = [\"A\", \"A\"]\n"),
            with(
                "[[check]]\nid=\"b\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\ntimeout_secs=3600\n\
                 [[check]]\nid=\"c\"\nkind=\"k\"\nrun=\"r\"\nrequired=true\ntimeout_secs=3600\n",
            ),
        ];
        for b in &bad {
            assert!(parse(b.as_bytes()).is_err(), "accepted:\n{b}");
        }
        assert!(parse(b"version = 0\n\xff").is_err());
        let mut big = with("");
        big.push_str(&"#".repeat(64 * 1024));
        assert!(parse(big.as_bytes()).is_err());
        assert!(parse(with("[runs]\nremote=\"origin\"\nbranch=\"vibecheck/runs\"\nfull_results=true\n").as_bytes()).is_ok());
    }
}
