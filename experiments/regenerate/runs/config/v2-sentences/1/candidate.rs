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

/// Id of the setup step at zero-based `index`: `setup-1` for the first.
pub fn setup_id(index: usize) -> String {
    format!("setup-{}", index + 1)
}

/// Log path of the setup step at zero-based `index`: `logs/setup/1.log` for the first.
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
    locks: Option<Vec<String>>,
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
    let raw: RawConfig =
        toml::from_str(text).map_err(|e| format!("{CONFIG_FILE}: {e}"))?;

    if raw.version != 0 {
        return Err(format!("{CONFIG_FILE}: version must be 0, not {}", raw.version));
    }

    let parallel = raw.parallel.unwrap_or(1);
    if !(1..=MAX_PARALLEL).contains(&parallel) {
        return Err(format!(
            "{CONFIG_FILE}: parallel must be 1 to {MAX_PARALLEL}, not {parallel}"
        ));
    }

    let env_pass = raw.env.map(|e| e.pass).unwrap_or_default();
    if env_pass.len() > MAX_ENV_PASS {
        return Err(format!(
            "{CONFIG_FILE}: env.pass lists {} names, over the limit of {MAX_ENV_PASS}",
            env_pass.len()
        ));
    }
    for (i, name) in env_pass.iter().enumerate() {
        check_env_name(name)?;
        if env_pass[..i].contains(name) {
            return Err(format!("{CONFIG_FILE}: env.pass lists {name:?} twice"));
        }
    }

    let cache_dirs = raw.cache_dirs.unwrap_or_default();
    if cache_dirs.len() > MAX_CACHE_DIRS {
        return Err(format!(
            "{CONFIG_FILE}: {} cache_dirs, over the limit of {MAX_CACHE_DIRS}",
            cache_dirs.len()
        ));
    }
    for (i, dir) in cache_dirs.iter().enumerate() {
        check_cache_dir(dir)?;
        for other in &cache_dirs[..i] {
            if other == dir {
                return Err(format!("{CONFIG_FILE}: cache dir {dir:?} is listed twice"));
            }
            if is_inside(dir, other) || is_inside(other, dir) {
                return Err(format!(
                    "{CONFIG_FILE}: cache dirs {other:?} and {dir:?} are nested"
                ));
            }
        }
    }

    let raw_setup = raw.setup.unwrap_or_default();
    if raw_setup.len() > MAX_SETUP_STEPS {
        return Err(format!(
            "{CONFIG_FILE}: {} setup steps, over the limit of {MAX_SETUP_STEPS}",
            raw_setup.len()
        ));
    }
    let raw_checks = raw.check.unwrap_or_default();
    if raw_checks.is_empty() {
        return Err(format!("{CONFIG_FILE}: there must be at least one check"));
    }
    if raw_checks.len() > MAX_CHECKS {
        return Err(format!(
            "{CONFIG_FILE}: {} checks, over the limit of {MAX_CHECKS}",
            raw_checks.len()
        ));
    }

    let mut total_secs: u64 = 0;
    let mut setup = Vec::with_capacity(raw_setup.len());
    for (index, step) in raw_setup.into_iter().enumerate() {
        let id = setup_id(index);
        check_run(&id, &step.run)?;
        let secs = check_timeout(&id, step.timeout_secs)?;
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
            return Err(format!("{CONFIG_FILE}: check id {:?} is used twice", check.id));
        }
        check_kind(&check.id, &check.kind)?;
        check_run(&check.id, &check.run)?;
        let secs = check_timeout(&check.id, check.timeout_secs)?;
        total_secs += secs;
        let locks = check.locks.unwrap_or_default();
        if locks.len() > MAX_LOCKS {
            return Err(format!(
                "{CONFIG_FILE}: check {:?} lists {} locks, over the limit of {MAX_LOCKS}",
                check.id,
                locks.len()
            ));
        }
        for (i, lock) in locks.iter().enumerate() {
            check_lock(&check.id, lock)?;
            if locks[..i].contains(lock) {
                return Err(format!(
                    "{CONFIG_FILE}: check {:?} lists lock {lock:?} twice",
                    check.id
                ));
            }
        }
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
    if total_secs > MAX_RUN_SECS {
        return Err(format!(
            "{CONFIG_FILE}: timeouts add up to {total_secs} s, over the limit of {MAX_RUN_SECS} s"
        ));
    }
    if !checks.iter().any(|c| c.required) {
        return Err(format!(
            "{CONFIG_FILE}: no check is required, so nothing could pass"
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
        parallel: usize::try_from(parallel).map_err(|e| e.to_string())?,
        runs,
    })
}

pub fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return Err(format!(
            "check id {id:?} must be 1 to {MAX_ID_BYTES} bytes"
        ));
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

fn check_timeout(id: &str, secs: Option<u64>) -> Result<u64, String> {
    let secs = secs.unwrap_or(DEFAULT_TIMEOUT_SECS);
    if !(1..=MAX_TIMEOUT_SECS).contains(&secs) {
        return Err(format!(
            "{CONFIG_FILE}: {id}: timeout_secs must be 1 to {MAX_TIMEOUT_SECS}, not {secs}"
        ));
    }
    Ok(secs)
}

fn check_run(id: &str, run: &str) -> Result<(), String> {
    if run.is_empty() || run.len() > MAX_COMMAND_BYTES {
        return Err(format!(
            "{CONFIG_FILE}: {id}: run must be 1 to {MAX_COMMAND_BYTES} bytes"
        ));
    }
    if run.trim().is_empty() {
        return Err(format!("{CONFIG_FILE}: {id}: run is only whitespace"));
    }
    if run.contains('\0') {
        return Err(format!("{CONFIG_FILE}: {id}: run contains NUL"));
    }
    Ok(())
}

fn check_kind(id: &str, kind: &str) -> Result<(), String> {
    if kind.is_empty() || kind.len() > MAX_KIND_BYTES {
        return Err(format!(
            "{CONFIG_FILE}: {id}: kind must be 1 to {MAX_KIND_BYTES} bytes"
        ));
    }
    if kind.chars().any(char::is_control) {
        return Err(format!("{CONFIG_FILE}: {id}: kind contains a control character"));
    }
    Ok(())
}

fn check_lock(id: &str, lock: &str) -> Result<(), String> {
    if lock.is_empty()
        || lock.len() > MAX_ID_BYTES
        || !lock
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        return Err(format!(
            "{CONFIG_FILE}: {id}: lock {lock:?} must be 1 to {MAX_ID_BYTES} lowercase letters, digits, '-' or '_'"
        ));
    }
    Ok(())
}

fn check_env_name(name: &str) -> Result<(), String> {
    let bytes = name.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= MAX_ID_BYTES
        && (bytes[0].is_ascii_alphabetic() || bytes[0] == b'_')
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_');
    if !ok {
        return Err(format!(
            "{CONFIG_FILE}: env.pass name {name:?} is not a plain variable name"
        ));
    }
    Ok(())
}

fn is_path_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/')
}

fn check_cache_dir(dir: &str) -> Result<(), String> {
    if dir.is_empty() || dir.len() > MAX_ID_BYTES || !dir.bytes().all(is_path_byte) {
        return Err(format!(
            "{CONFIG_FILE}: cache dir {dir:?} must be 1 to {MAX_ID_BYTES} bytes of letters, digits, '_', '-', '.' and '/'"
        ));
    }
    for segment in dir.split('/') {
        if matches!(segment, "" | "." | ".." | ".git") {
            return Err(format!(
                "{CONFIG_FILE}: cache dir {dir:?} must be a plain relative path inside the worktree"
            ));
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
    let ok = !name.is_empty()
        && name.len() <= MAX_ID_BYTES
        && name.bytes().all(is_path_byte)
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//");
    if !ok {
        return Err(format!("{CONFIG_FILE}: {what} {name:?} is not a plain name"));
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
            "version = 0\n[[check]]\nid = \"a\"\nkind = \"k\"\nrun = \"true\"\nrequired = true\n{extra_check}"
        )
    }

    fn err(s: &str) {
        assert!(parse(s.as_bytes()).is_err(), "expected error for:\n{s}");
    }

    fn ok(s: &str) -> Config {
        match parse(s.as_bytes()) {
            Ok(c) => c,
            Err(e) => panic!("{e}\n{s}"),
        }
    }

    #[test]
    fn example() {
        let c = ok(EXAMPLE);
        assert_eq!(c.env_pass, ["PATH", "HOME", "CARGO_HOME"]);
        assert_eq!(c.parallel, 2);
        assert_eq!(c.setup[0].id, "setup-1");
        assert_eq!(c.setup[1].id, "setup-2");
        assert_eq!(c.setup[1].log_path, "logs/setup/2.log");
        assert_eq!(c.setup[0].timeout_ms, 900_000);
        assert!(c.setup[0].required && c.setup[0].kind == "setup" && c.setup[0].locks.is_empty());
        assert_eq!(c.checks[0].id, "fmt");
        assert!(c.checks[0].required);
        assert!(!c.checks[1].required);
        assert_eq!(c.checks[0].timeout_ms, 900_000);
        assert_eq!(c.checks[1].timeout_ms, 1_200_000);
        assert_eq!(c.checks[1].log_path, "logs/test.log");
        assert_eq!(c.steps().count(), 4);
        assert!(!c.runs.unwrap().full_results);
        assert_eq!(ok(&with("")).parallel, 1);
    }

    #[test]
    fn rejections() {
        err(&with("requird = true"));
        err("version = 0\n[[check]]\nid = \"a\"\nkind = \"k\"\nrun = \"x\"\nrequired = false\n");
        err("version = 0\n[[check]]\nid = \"a\"\nkind = \"k\"\nrun = \"x\"\n");
        err(&with("[[check]]\nid = \"a\"\nkind = \"k\"\nrun = \"x\"\nrequired = false"));
        err(&with("[[check]]\nid = \"../x\"\nkind = \"k\"\nrun = \"x\"\nrequired = false"));
        err(&with("[[check]]\nid = \"setup-1\"\nkind = \"k\"\nrun = \"x\"\nrequired = false"));
        err(&with("timeout_secs = 0"));
        err(&with("timeout_secs = 3601"));
        err(&with("locks = [\"a\", \"a\"]"));
        err(&with("locks = [\"\"]"));
        err(&with("locks = [\"A\"]"));
        err(&with("[[setup]]\nrun = \"x\"\nid = \"s\""));
        err(&with("[[setup]]\nrun = \"   \""));
        err(&with("[runs]\nremote = \"origin\"\nbranch = \"b\""));
        err(&with("[runs]\nremote = \"origin\"\nbranch = \"b.lock\"\nfull_results = true"));
        err(&with("[runs]\nremote = \"-o\"\nbranch = \"b\"\nfull_results = true"));
        err(&with("[runs]\nremote = \"o\"\nbranch = \"a..b\"\nfull_results = true\nx = 1"));
        ok(&with("[runs]\nremote = \"o\"\nbranch = \"a/b\"\nfull_results = true"));
        err(&format!("parallel = 2.0\n{}", with("")));
        err(&format!("parallel = 0\n{}", with("")));
        err(&format!("parallel = 17\n{}", with("")));
        err(&with("").replace("version = 0", "version = \"0\""));
        err(&with("").replace("version = 0", "version = 1"));
        err(&with("").replace("required = true", "required = \"true\""));
        err(&format!("cache_dirs = [\"../target\"]\n{}", with("")));
        err(&format!("cache_dirs = [\"a\", \"a/b\"]\n{}", with("")));
        err(&format!("cache_dirs = [\"a/b\", \"a\"]\n{}", with("")));
        err(&format!("cache_dirs = [\"a/.git\"]\n{}", with("")));
        err(&format!("cache_dirs = [\"a/\"]\n{}", with("")));
        ok(&format!("cache_dirs = [\"a\", \"ab\"]\n{}", with("")));
        err(&format!("[env]\npass = [\"1A\"]\n{}", with("")));
        err(&format!("[env]\npass = [\"A\", \"A\"]\n{}", with("")));
        err(&with("[[check]]\nid = \"b\"\nkind = \"k\\u0007\"\nrun = \"x\"\nrequired = false"));
        let three: String = (0..3)
            .map(|i| format!("[[check]]\nid = \"c{i}\"\nkind = \"k\"\nrun = \"x\"\nrequired = false\ntimeout_secs = 3000\n"))
            .collect();
        err(&with(&three));
        let mut big = with("").into_bytes();
        big.extend(std::iter::repeat_n(b'#', 70 * 1024));
        assert!(parse(&big).is_err());
        assert!(parse(b"version = 0\n# \xff\n").is_err());
    }
}
