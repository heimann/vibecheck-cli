//! Parses and bounds-checks `vibecheck.toml`.
//!
//! Unknown keys are errors: a typo such as `requird = true` must not quietly
//! turn a required check into an optional one.

use serde::Deserialize;

use crate::bundle::Change;
use crate::claims::{is_plain_path, path_matches};
use crate::limits::{
    DEFAULT_TIMEOUT_SECS, MAX_CACHE_DIRS, MAX_CHECKS, MAX_COMMAND_BYTES, MAX_CONFIG_BYTES,
    MAX_DEPENDS_ON, MAX_ENV_PASS, MAX_ID_BYTES, MAX_KIND_BYTES, MAX_LOCKS, MAX_PARALLEL,
    MAX_PATH_BYTES, MAX_RUN_SECS, MAX_SETUP_STEPS, MAX_TIMEOUT_SECS,
};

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
    #[serde(default)]
    claims: RawClaims,
}

/// How claim tests run on the new code.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClaims {
    /// How many claim tests may run at once; default 1.
    parallel: Option<u64>,
    #[serde(default)]
    locks: Vec<RawClaimLock>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClaimLock {
    lock: String,
    /// A claim test holds `lock` when any of its test files matches one of
    /// these, matched like `depends_on`.
    files: Vec<String>,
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
    /// Fixed values for every step, such as `CI = "true"`.
    #[serde(default)]
    set: std::collections::BTreeMap<String, String>,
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
    /// Run only when a changed path matches one of these.
    when_changed: Option<Vec<String>>,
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
    /// The check runs only when a changed path matches one of these; empty
    /// means it always runs. Setup steps always run.
    pub when_changed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub env_pass: Vec<String>,
    /// `[env] set`: fixed values every step gets, sorted by name.
    pub env_set: Vec<(String, String)>,
    pub cache_dirs: Vec<String>,
    pub setup: Vec<Step>,
    pub checks: Vec<Step>,
    /// How many checks may run at once, 1 to `MAX_PARALLEL`.
    pub parallel: usize,
    /// Where each checkout's run log is published after every run.
    pub runs: Option<RunsTarget>,
    /// How many claim tests may run at once on the new code, 1 to
    /// `MAX_PARALLEL`.
    pub claims_parallel: usize,
    /// (lock, globs): claim tests with a test file matching a lock's globs
    /// never run at the same time.
    pub claim_locks: Vec<(String, Vec<String>)>,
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

    /// The locks a claim test with these test files holds.
    pub fn claim_test_locks(&self, files: &[String]) -> Vec<String> {
        self.claim_locks
            .iter()
            .filter(|(_, globs)| {
                files
                    .iter()
                    .any(|f| globs.iter().any(|g| crate::claims::path_matches(g, f)))
            })
            .map(|(lock, _)| lock.clone())
            .collect()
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
    let env_set = check_env_set(raw.env.set, &env_pass)?;
    let cache_dirs = check_cache_dirs(raw.env.cache_dirs)?;
    let setup = convert_setup(raw.setup)?;
    let checks = convert_checks(raw.check)?;
    let runs = raw.runs.map(check_runs).transpose()?;
    let parallel = check_parallel("parallel", raw.parallel)?;
    let claims_parallel = check_parallel("claims.parallel", raw.claims.parallel)?;
    let claim_locks = check_claim_locks(raw.claims.locks)?;
    let config = Config {
        env_pass,
        env_set,
        cache_dirs,
        setup,
        checks,
        parallel,
        runs,
        claims_parallel,
        claim_locks,
    };
    // The steps every run takes must fit; the rest are counted per run.
    let always: Vec<Step> = config
        .checks
        .iter()
        .filter(|c| c.when_changed.is_empty())
        .cloned()
        .collect();
    check_budget(&config.setup, &always)?;
    assert!(config
        .checks
        .iter()
        .any(|c| c.required && c.when_changed.is_empty()));
    Ok(config)
}

/// The run limit counts setup and the checks this run takes, never the
/// skipped ones, and is never raised to fit.
pub fn check_budget(setup: &[Step], checks: &[Step]) -> Result<(), String> {
    let total_ms: u64 = setup.iter().chain(checks).map(|s| s.timeout_ms).sum();
    if total_ms > MAX_RUN_SECS * 1000 {
        return Err(format!(
            "{CONFIG_FILE}: the timeouts of the steps this run takes add up to {} s, more than the \
             {MAX_RUN_SECS} s a run may take (setup steps without timeout_secs count \
             {DEFAULT_TIMEOUT_SECS} s)",
            total_ms / 1000
        ));
    }
    Ok(())
}

/// The checks this change runs and the ones it skips, each in config order.
/// A check with `when_changed` runs only when a changed path matches one of
/// its patterns, and every check runs when vibecheck.toml itself changed.
pub fn select(checks: &[Step], change: &Change) -> (Vec<Step>, Vec<Step>) {
    checks
        .iter()
        .cloned()
        .partition(|c| change.config_changed || runs_for(&c.when_changed, &change.paths))
}

/// Whether a check with these `when_changed` patterns runs for these paths.
pub fn runs_for(when_changed: &[String], paths: &[String]) -> bool {
    when_changed.is_empty()
        || paths
            .iter()
            .any(|p| when_changed.iter().any(|w| path_matches(w, p)))
}

fn valid_var_name(name: &str) -> bool {
    let valid_first = name
        .bytes()
        .next()
        .is_some_and(|b| b == b'_' || b.is_ascii_alphabetic());
    let valid_rest = name.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric());
    valid_first && valid_rest && name.len() <= MAX_ID_BYTES
}

/// `[env] set`: valid names, bounded values, none also passed, and never
/// the variable vibecheck sets itself.
fn check_env_set(
    set: std::collections::BTreeMap<String, String>,
    pass: &[String],
) -> Result<Vec<(String, String)>, String> {
    if set.len() > MAX_ENV_PASS {
        return Err(format!("env.set lists more than {MAX_ENV_PASS} variables"));
    }
    for (name, value) in &set {
        if !valid_var_name(name) {
            return Err(format!("env.set: invalid variable name {name:?}"));
        }
        if pass.contains(name) {
            return Err(format!(
                "env.set: {name} is also in env.pass; pass it or set it, not both"
            ));
        }
        if name == "VIBECHECK_BASE_COMMIT" {
            return Err("env.set: VIBECHECK_BASE_COMMIT is set by vibecheck".into());
        }
        if value.len() > crate::limits::MAX_ENV_VALUE_BYTES {
            return Err(format!("env.set: {name}'s value is too long"));
        }
    }
    Ok(set.into_iter().collect())
}

fn check_env_pass(names: Vec<String>) -> Result<Vec<String>, String> {
    if names.len() > MAX_ENV_PASS {
        return Err(format!("env.pass lists more than {MAX_ENV_PASS} variables"));
    }
    for (i, name) in names.iter().enumerate() {
        if !valid_var_name(name) {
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
            when_changed: Vec::new(),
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
    if !raw.iter().any(|c| c.required && c.when_changed.is_none()) {
        return Err(format!(
            "{CONFIG_FILE}: every required check has when_changed, so a run could check nothing; \
             leave it off at least one"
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
        let when_changed = check_when_changed(&c.id, c.when_changed)?;
        let log_path = check_log_path(&c.id);
        steps.push(Step {
            id: c.id,
            kind: c.kind,
            run: c.run,
            required: c.required,
            timeout_ms,
            log_path,
            locks: c.locks,
            when_changed,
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

fn check_parallel(what: &str, n: Option<u64>) -> Result<usize, String> {
    match n.unwrap_or(1) {
        n @ 1..=MAX_PARALLEL => Ok(n as usize),
        n => Err(format!(
            "{CONFIG_FILE}: {what} must be 1 to {MAX_PARALLEL}, found {n}"
        )),
    }
}

fn check_claim_locks(raw: Vec<RawClaimLock>) -> Result<Vec<(String, Vec<String>)>, String> {
    if raw.len() > MAX_LOCKS {
        return Err(format!("claims.locks: more than {MAX_LOCKS} locks"));
    }
    let names: Vec<String> = raw.iter().map(|l| l.lock.clone()).collect();
    check_locks("claims.locks", &names)?;
    let mut out = Vec::with_capacity(raw.len());
    for l in raw {
        if l.files.is_empty() || l.files.len() > MAX_DEPENDS_ON {
            return Err(format!(
                "claims.locks: {} must list 1 to {MAX_DEPENDS_ON} paths",
                l.lock
            ));
        }
        for f in &l.files {
            if f.is_empty() || f.len() > MAX_PATH_BYTES || f.starts_with('/') || f.contains('\0') {
                return Err(format!("claims.locks: {}: invalid path {f:?}", l.lock));
            }
        }
        out.push((l.lock, l.files));
    }
    Ok(out)
}

/// Patterns as `depends_on` takes them, minus `**` alone, which would only
/// say the check always runs.
fn check_when_changed(id: &str, raw: Option<Vec<String>>) -> Result<Vec<String>, String> {
    let Some(list) = raw else {
        return Ok(Vec::new());
    };
    if list.is_empty() || list.len() > MAX_DEPENDS_ON {
        return Err(format!(
            "{id}: when_changed must list 1 to {MAX_DEPENDS_ON} paths, or be left off"
        ));
    }
    for (i, w) in list.iter().enumerate() {
        if w == "**" || !is_plain_path(w, true) {
            return Err(format!("{id}: when_changed: invalid path {w:?}"));
        }
        if list[..i].contains(w) {
            return Err(format!("{id}: when_changed: {w} is listed twice"));
        }
    }
    Ok(list)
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

#[cfg(test)]
mod tests {
    use super::*;

    const SPEC_EXAMPLE: &str = r#"
version = 0

[env]
pass = ["PATH", "HOME", "CARGO_HOME"]  # everything else is scrubbed
cache_dirs = ["target"]                 # linked in from the main checkout

[[setup]]
run = "cargo fetch --locked"

[[check]]
id = "tests"
kind = "test"
run = "cargo test --locked"
required = true
timeout_secs = 900

[[check]]
id = "lint"
kind = "static-analysis"
run = "cargo clippy --all-targets -- -D warnings"
required = true

[[check]]
id = "audit"
kind = "security"
run = "cargo audit"
required = false
"#;

    #[test]
    fn parses_the_spec_example() {
        let c = parse(SPEC_EXAMPLE.as_bytes()).unwrap();
        assert_eq!(c.env_pass, ["PATH", "HOME", "CARGO_HOME"]);
        assert_eq!(c.setup[0].id, "setup-1");
        assert_eq!(c.setup[0].log_path, "logs/setup/1.log");
        let ids: Vec<_> = c
            .checks
            .iter()
            .map(|s| (s.id.as_str(), s.required))
            .collect();
        assert_eq!(ids, [("tests", true), ("lint", true), ("audit", false)]);
        assert_eq!(c.checks[1].timeout_ms, DEFAULT_TIMEOUT_SECS * 1000);
        assert_eq!(c.checks[0].log_path, "logs/tests.log");
    }

    #[test]
    fn rejects_configs_that_could_weaken_checks_silently() {
        let typo = SPEC_EXAMPLE.replace("required = true\ntimeout", "requird = true\ntimeout");
        assert!(
            parse(typo.as_bytes()).is_err(),
            "unknown key must be an error"
        );
        let none_required = SPEC_EXAMPLE.replace("required = true", "required = false");
        assert!(parse(none_required.as_bytes()).is_err());
        let dup = SPEC_EXAMPLE.replace("id = \"lint\"", "id = \"tests\"");
        assert!(parse(dup.as_bytes()).is_err());
        let traversal = SPEC_EXAMPLE.replace("id = \"lint\"", "id = \"../x\"");
        assert!(parse(traversal.as_bytes()).is_err());
        let escape = SPEC_EXAMPLE.replace("[\"target\"]", "[\"../target\"]");
        assert!(parse(escape.as_bytes()).is_err());
        let v1 = SPEC_EXAMPLE.replace("version = 0", "version = 1");
        assert!(parse(v1.as_bytes()).is_err());
        let long = SPEC_EXAMPLE.replace("timeout_secs = 900", "timeout_secs = 3601");
        assert!(parse(long.as_bytes()).is_err());
        // 3600 + 900 (lint default) + 900 (setup default) = 5400 s fits; 3 x 3600 does not.
        let near = SPEC_EXAMPLE.replace("timeout_secs = 900", "timeout_secs = 3600");
        assert!(parse(near.as_bytes()).is_ok());
        let total = near.replace(
            "required = true\n\n",
            "required = true\ntimeout_secs = 3600\n\n",
        );
        assert!(
            parse(total.as_bytes()).is_err(),
            "total run time is bounded"
        );
    }

    #[test]
    fn when_changed_checks_run_only_for_their_files_and_count_only_then() {
        let slow =
            "required = true\ntimeout_secs = 3600\nwhen_changed = [\"ui/**\", \"Cargo.lock\"]\n\n";
        let text = SPEC_EXAMPLE.replace("required = true\n\n", slow);
        let c = parse(text.as_bytes()).unwrap();
        assert_eq!(c.checks[1].when_changed, ["ui/**", "Cargo.lock"]);
        let change = |paths: &[&str], config_changed| Change {
            files_changed: paths.len() as u64,
            insertions: 0,
            deletions: 0,
            paths: paths.iter().map(|p| p.to_string()).collect(),
            config_changed,
        };
        let ids = |steps: Vec<Step>| steps.into_iter().map(|s| s.id).collect::<Vec<_>>();
        let (run, skip) = select(&c.checks, &change(&["src/a.rs", "uix/b"], false));
        assert_eq!(
            (ids(run), ids(skip)),
            (vec!["tests".into(), "audit".into()], vec!["lint".into()])
        );
        let (run, _) = select(&c.checks, &change(&["ui/a/b.tsx"], false));
        assert_eq!(run.len(), 3);
        let (run, _) = select(&c.checks, &change(&["vibecheck.toml"], true));
        assert_eq!(run.len(), 3, "a config change runs every check");
        // 900 setup + 900 tests + 3600 lint + 900 audit = 6300 s fits; a second
        // 3600 s check that runs as well does not.
        assert!(check_budget(&c.setup, &c.checks).is_ok());
        let mut over = c.checks.clone();
        over.push(Step {
            id: "x".into(),
            ..c.checks[1].clone()
        });
        assert!(check_budget(&c.setup, &over).is_err());
        for bad in ["[]", "[\"**\"]", "[\"../x\"]", "[\"a\", \"a\"]"] {
            let t = SPEC_EXAMPLE.replace(
                "required = true\n\n",
                &format!("required = true\nwhen_changed = {bad}\n\n"),
            );
            assert!(parse(t.as_bytes()).is_err(), "when_changed = {bad}");
        }
        let all_conditional = SPEC_EXAMPLE
            .replace(
                "required = true\ntimeout_secs = 900",
                "required = true\ntimeout_secs = 900\nwhen_changed = [\"a\"]",
            )
            .replace(
                "required = true\n\n",
                "required = true\nwhen_changed = [\"a\"]\n\n",
            );
        assert!(parse(all_conditional.as_bytes())
            .unwrap_err()
            .contains("could check nothing"));
    }

    #[test]
    fn parallel_and_locks_are_bounded() {
        assert_eq!(parse(SPEC_EXAMPLE.as_bytes()).unwrap().parallel, 1);
        let together = SPEC_EXAMPLE.replace("version = 0\n", "version = 0\nparallel = 4\n");
        assert_eq!(parse(together.as_bytes()).unwrap().parallel, 4);
        for n in ["0", "17", "-1"] {
            let bad =
                SPEC_EXAMPLE.replace("version = 0\n", &format!("version = 0\nparallel = {n}\n"));
            assert!(parse(bad.as_bytes()).is_err(), "parallel = {n}");
        }
        let locked =
            SPEC_EXAMPLE.replace("timeout_secs = 900", "timeout_secs = 900\nlocks = [\"db\"]");
        assert_eq!(parse(locked.as_bytes()).unwrap().checks[0].locks, ["db"]);
        for bad in [r#"[""]"#, r#"["DB"]"#, r#"["db", "db"]"#, r#"["a/b"]"#] {
            let text = SPEC_EXAMPLE.replace(
                "timeout_secs = 900",
                &format!("timeout_secs = 900\nlocks = {bad}"),
            );
            assert!(parse(text.as_bytes()).is_err(), "locks = {bad}");
        }
    }

    #[test]
    fn claim_tests_take_locks_by_their_files() {
        let plain = parse(SPEC_EXAMPLE.as_bytes()).unwrap();
        assert_eq!(plain.claims_parallel, 1);
        let text = format!(
            "{SPEC_EXAMPLE}\n[claims]\nparallel = 3\nlocks = [{{ lock = \"web\", files = [\"web/**\"] }}, \
             {{ lock = \"db\", files = [\"server/test\", \"db.sql\"] }}]\n"
        );
        let c = parse(text.as_bytes()).unwrap();
        assert_eq!(c.claims_parallel, 3);
        let files = |f: &[&str]| f.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(c.claim_test_locks(&files(&["web/test/a.ts"])), ["web"]);
        assert_eq!(
            c.claim_test_locks(&files(&["server/test/x.exs", "web/a"])),
            ["web", "db"]
        );
        assert!(c
            .claim_test_locks(&files(&["webby/a.ts", "server/testing/x"]))
            .is_empty());
        assert!(c.claim_test_locks(&[]).is_empty());
        for bad in [
            "parallel = 0",
            "parallel = 17",
            "locks = [{ lock = \"Web\", files = [\"web/**\"] }]",
            "locks = [{ lock = \"web\", files = [] }]",
            "locks = [{ lock = \"web\", files = [\"/abs\"] }]",
            "locks = [{ lock = \"web\" }]",
            "locks = [{ lock = \"a\", files = [\"x\"] }, { lock = \"a\", files = [\"y\"] }]",
            "paralel = 2",
        ] {
            let text = format!("{SPEC_EXAMPLE}\n[claims]\n{bad}\n");
            assert!(parse(text.as_bytes()).is_err(), "[claims] {bad}");
        }
    }
}
