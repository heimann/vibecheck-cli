//! The report format, `vibecheck/sim-report/v1`: JSON lines a property
//! runner appends to the file named by `VIBECHECK_SIM_REPORT`. Each property
//! writes one `start`, one `regression` per kept failure it replayed, one
//! `failure` per failing case it found (after shrinking), and one `end`.
//! See `simulation/README.md` for the full description.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::digest::{is_checkpoint, is_lower_hex};
use crate::limits::*;

/// How the driver marks report lines in its own log. The driver prints the
/// runner's own output with a different prefix, so a runner cannot forge one.
pub const LOG_PREFIX: &str = "vibecheck-sim-report: ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pass,
    Fail,
    /// The input no longer reaches the property (a precondition rejects it).
    Discard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case", deny_unknown_fields)]
pub enum Line {
    Start {
        property: String,
        runner: String,
        seed: String,
        cases: u64,
    },
    Regression {
        property: String,
        id: String,
        outcome: Outcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Failure {
        property: String,
        seed: String,
        /// The 1-based number of the case that failed first, before shrinking.
        case: u64,
        /// The shrunk input, as the runner renders it for people.
        input: String,
        shrinks: u64,
        /// Runner-specific data that replays the shrunk input exactly.
        replay: Value,
        message: String,
    },
    End {
        property: String,
        passed: u64,
        discarded: u64,
        failed: u64,
        labels: BTreeMap<String, u64>,
        /// The input chain over every case that reached the property.
        digest: String,
        /// The chain at 1, 10, 100, ... cases.
        checkpoints: BTreeMap<String, String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub seed: String,
    pub case: u64,
    pub input: String,
    pub shrinks: u64,
    pub replay: Value,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    pub passed: u64,
    pub discarded: u64,
    pub failed: u64,
    pub labels: BTreeMap<String, u64>,
    pub digest: String,
    pub checkpoints: BTreeMap<u64, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PropertyRun {
    pub name: String,
    pub runner: String,
    pub seed: String,
    pub cases_requested: u64,
    /// `(id, outcome, message)` for each kept failure replayed.
    pub regressions: Vec<(String, Outcome, Option<String>)>,
    pub failures: Vec<Failure>,
    pub end: End,
}

/// A whole report, properties in the order they started.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    pub properties: Vec<PropertyRun>,
}

impl Report {
    pub fn get(&self, name: &str) -> Option<&PropertyRun> {
        self.properties.iter().find(|p| p.name == name)
    }
}

/// The report lines in a driver log, without their prefix.
pub fn lines_in_log(log: &str) -> Vec<&str> {
    log.lines()
        .filter_map(|l| l.strip_prefix(LOG_PREFIX))
        .collect()
}

/// Parses report lines. Any malformed, unbounded or out-of-order line is an
/// error: a report that cannot be read whole shows nothing.
pub fn parse<'a>(lines: impl IntoIterator<Item = &'a str>) -> Result<Report, String> {
    let mut p = Parser::default();
    for (n, raw) in lines.into_iter().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        if n >= MAX_REPORT_LINES {
            return Err(format!("report has more than {MAX_REPORT_LINES} lines"));
        }
        if raw.len() > MAX_LINE_BYTES {
            return Err(format!(
                "report line {} is over {MAX_LINE_BYTES} bytes",
                n + 1
            ));
        }
        let line: Line =
            serde_json::from_str(raw).map_err(|e| format!("report line {}: {e}", n + 1))?;
        p.line(line)
            .map_err(|e| format!("report line {}: {e}", n + 1))?;
    }
    p.finish()
}

#[derive(Default)]
struct Parser {
    open: BTreeMap<String, Partial>,
    done: BTreeSet<String>,
    order: Vec<String>,
    finished: BTreeMap<String, PropertyRun>,
}

impl Parser {
    fn line(&mut self, line: Line) -> Result<(), String> {
        match line {
            Line::Start {
                property,
                runner,
                seed,
                cases,
            } => self.start(property, runner, seed, cases),
            Line::Regression {
                property,
                id,
                outcome,
                message,
            } => {
                let p = self.running(&property)?;
                check_id(&id)?;
                if let Some(m) = &message {
                    check_text("message", m, MAX_MESSAGE_BYTES)?;
                }
                if p.regressions.len() >= MAX_REGRESSIONS {
                    return Err(format!("more than {MAX_REGRESSIONS} regressions"));
                }
                p.regressions.push((id, outcome, message));
                Ok(())
            }
            Line::Failure {
                property,
                seed,
                case,
                input,
                shrinks,
                replay,
                message,
            } => {
                check_seed(&seed)?;
                check_text("input", &input, MAX_INPUT_BYTES)?;
                check_text("message", &message, MAX_MESSAGE_BYTES)?;
                let replay_len = serde_json::to_string(&replay).map_or(usize::MAX, |s| s.len());
                if replay_len > MAX_REPLAY_BYTES {
                    return Err(format!("replay data over {MAX_REPLAY_BYTES} bytes"));
                }
                let p = self.running(&property)?;
                if p.failures.len() >= MAX_REGRESSIONS {
                    return Err(format!("more than {MAX_REGRESSIONS} failures"));
                }
                p.failures.push(Failure {
                    seed,
                    case,
                    input,
                    shrinks,
                    replay,
                    message,
                });
                Ok(())
            }
            Line::End {
                property,
                passed,
                discarded,
                failed,
                labels,
                digest,
                checkpoints,
            } => {
                let end = check_end(passed, discarded, failed, labels, digest, checkpoints)?;
                self.end(property, end)
            }
        }
    }

    fn start(
        &mut self,
        property: String,
        runner: String,
        seed: String,
        cases: u64,
    ) -> Result<(), String> {
        check_name(&property)?;
        check_text("runner", &runner, MAX_NAME_BYTES)?;
        check_seed(&seed)?;
        if self.open.contains_key(&property) || self.done.contains(&property) {
            return Err(format!("property {property:?} started twice"));
        }
        if self.order.len() >= MAX_PROPERTIES {
            return Err(format!("more than {MAX_PROPERTIES} properties"));
        }
        if cases > MAX_CASES {
            return Err(format!("more than {MAX_CASES} cases asked for"));
        }
        self.order.push(property.clone());
        let p = Partial {
            runner,
            seed,
            cases,
            regressions: Vec::new(),
            failures: Vec::new(),
        };
        self.open.insert(property, p);
        Ok(())
    }

    fn running(&mut self, name: &str) -> Result<&mut Partial, String> {
        self.open
            .get_mut(name)
            .ok_or_else(|| format!("line for property {name:?}, which is not running"))
    }

    fn end(&mut self, property: String, end: End) -> Result<(), String> {
        let p = self
            .open
            .remove(&property)
            .ok_or_else(|| format!("end for property {property:?}, which is not running"))?;
        if end.failed != p.failures.len() as u64 {
            return Err(format!(
                "property {property:?} says {} failed but reported {}",
                end.failed,
                p.failures.len()
            ));
        }
        self.done.insert(property.clone());
        self.finished
            .insert(property.clone(), p.finish(property, end));
        Ok(())
    }

    fn finish(mut self) -> Result<Report, String> {
        if let Some(name) = self.open.keys().next() {
            return Err(format!("property {name:?} started but never ended"));
        }
        let properties = self
            .order
            .iter()
            .filter_map(|n| self.finished.remove(n))
            .collect();
        Ok(Report { properties })
    }
}

struct Partial {
    runner: String,
    seed: String,
    cases: u64,
    regressions: Vec<(String, Outcome, Option<String>)>,
    failures: Vec<Failure>,
}

impl Partial {
    fn finish(self, name: String, end: End) -> PropertyRun {
        PropertyRun {
            name,
            runner: self.runner,
            seed: self.seed,
            cases_requested: self.cases,
            regressions: self.regressions,
            failures: self.failures,
            end,
        }
    }
}

fn check_end(
    passed: u64,
    discarded: u64,
    failed: u64,
    labels: BTreeMap<String, u64>,
    digest: String,
    checkpoints: BTreeMap<String, String>,
) -> Result<End, String> {
    let reached = passed
        .checked_add(failed)
        .filter(|r| *r <= MAX_CASES && discarded <= MAX_CASES)
        .ok_or_else(|| format!("more than {MAX_CASES} cases"))?;
    if labels.len() > MAX_LABELS {
        return Err(format!("more than {MAX_LABELS} labels"));
    }
    for (label, count) in &labels {
        check_text("label", label, MAX_LABEL_BYTES)?;
        if *count > reached {
            return Err(format!(
                "label {label:?} counted {count} of {reached} cases"
            ));
        }
    }
    if !is_lower_hex(&digest, 64) {
        return Err("digest is not 64 lowercase hex digits".into());
    }
    let mut points = BTreeMap::new();
    for (k, v) in checkpoints {
        let n: u64 = k
            .parse()
            .map_err(|_| format!("checkpoint {k:?} is not a number"))?;
        if !is_checkpoint(n) || n > reached || !is_lower_hex(&v, 64) {
            return Err(format!("bad checkpoint {k:?}"));
        }
        points.insert(n, v);
    }
    let mut k = 1u64;
    while k <= reached {
        if !points.contains_key(&k) {
            return Err(format!("checkpoint {k} is missing"));
        }
        k = k.saturating_mul(10);
    }
    Ok(End {
        passed,
        discarded,
        failed,
        labels,
        digest,
        checkpoints: points,
    })
}

pub fn check_name(name: &str) -> Result<(), String> {
    check_text("property name", name, MAX_NAME_BYTES)?;
    if name.is_empty() || name.chars().any(|c| c.is_control()) {
        return Err(format!("bad property name {name:?}"));
    }
    Ok(())
}

fn check_text(what: &str, s: &str, max: usize) -> Result<(), String> {
    if s.len() > max {
        return Err(format!("{what} is over {max} bytes"));
    }
    Ok(())
}

fn check_seed(seed: &str) -> Result<(), String> {
    if seed.is_empty() || seed.len() > 20 || !seed.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("seed {seed:?} is not a decimal number"));
    }
    seed.parse::<u64>()
        .map(|_| ())
        .map_err(|_| format!("seed {seed:?} is too big"))
}

pub fn check_id(id: &str) -> Result<(), String> {
    if !is_lower_hex(id, 16) {
        return Err(format!(
            "regression id {id:?} is not 16 lowercase hex digits"
        ));
    }
    Ok(())
}
