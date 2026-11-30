//! The OS side of the Rust harness: reads the settings the driver passes in
//! the environment, and appends report lines to the driver's report file.
//! Outside the driver (a plain `cargo test`), it runs with a fixed seed and
//! writes no report, so properties still work as ordinary tests.

use std::io::Write as _;
use std::sync::Mutex;

use crate::prop::{run_property, Gen, Settings};
use crate::regressions::{self, Entry};
use crate::report::Line;

pub const ENV_REPORT: &str = "VIBECHECK_SIM_REPORT";
pub const ENV_SEED: &str = "VIBECHECK_SIM_SEED";
pub const ENV_CASES: &str = "VIBECHECK_SIM_CASES";
/// Regressions files, separated by `:`.
pub const ENV_REGRESSIONS: &str = "VIBECHECK_SIM_REGRESSIONS";

/// Cases per property in a plain `cargo test`.
pub const DEFAULT_CASES: u64 = 100;

static REPORT: Mutex<()> = Mutex::new(());

fn env_u64(name: &str, default: u64) -> Result<u64, String> {
    match std::env::var(name) {
        Ok(v) => v
            .parse()
            .map_err(|_| format!("{name}={v:?} is not a number")),
        Err(_) => Ok(default),
    }
}

fn kept() -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    let paths = std::env::var(ENV_REGRESSIONS).unwrap_or_default();
    for path in paths.split(':').filter(|p| !p.is_empty()) {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
        out.extend(regressions::parse(&text).map_err(|e| format!("{path}: {e}"))?);
    }
    Ok(out)
}

fn append(lines: &[Line]) -> Result<(), String> {
    let Ok(path) = std::env::var(ENV_REPORT) else {
        return Ok(());
    };
    let mut text = String::new();
    for l in lines {
        text.push_str(&serde_json::to_string(l).map_err(|e| e.to_string())?);
        text.push('\n');
    }
    let _guard = REPORT
        .lock()
        .map_err(|_| "report lock poisoned".to_string())?;
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(&path)
        .map_err(|e| format!("{path}: {e}"))?;
    f.write_all(text.as_bytes())
        .map_err(|e| format!("{path}: {e}"))?;
    f.sync_all().map_err(|e| format!("{path}: {e}"))
}

/// Checks a property and panics, with the shrunk input, if it fails. Call it
/// from a `#[test]`. Under `vibecheck-sim run`, the seed, case count and kept
/// failures come from the driver, and the result goes to its report.
#[allow(clippy::panic)]
pub fn check<P>(name: &str, prop: P)
where
    P: Fn(&mut Gen) -> Result<(), String>,
{
    if let Err(e) = try_check(name, prop) {
        panic!("{e}");
    }
}

pub fn try_check<P>(name: &str, prop: P) -> Result<(), String>
where
    P: Fn(&mut Gen) -> Result<(), String>,
{
    let seed = env_u64(ENV_SEED, 0)?;
    let cases = env_u64(ENV_CASES, DEFAULT_CASES)?;
    let kept = kept()?;
    let lines = run_property(name, &Settings::new(seed, cases), &kept, prop);
    append(&lines)?;
    let mut problems = Vec::new();
    for l in &lines {
        match l {
            Line::Failure { case, seed, input, shrinks, message, .. } => problems.push(format!(
                "{name} failed on case {case} (seed {seed}), shrunk in {shrinks} steps to:\n  {input}\n  {message}"
            )),
            Line::Regression { id, outcome, message, .. } if *outcome != crate::report::Outcome::Pass => {
                problems.push(format!(
                    "{name}: kept failure {id} did not pass: {}",
                    message.as_deref().unwrap_or("discarded")
                ))
            }
            _ => {}
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}
