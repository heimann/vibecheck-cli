//! Deciding whether a run holds, and the numbers a `simulation` evidence
//! record carries. Readers recompute those numbers from the driver's log with
//! [`summarize`]; the driver decides pass or fail with [`judge`], which adds
//! the requirements from its command line and the kept failures.

use std::collections::BTreeMap;

use serde::Serialize;

use crate::digest::property_seed;
use crate::limits::MAX_COVER_RULES;
use crate::regressions::Entry;
use crate::report::{self, lines_in_log, Outcome, Report};

/// How the driver marks the determinism rerun's report lines in its log.
pub const RERUN_PREFIX: &str = "vibecheck-sim-rerun: ";
/// The last line of a passing driver log; the contract reads `inputs` from it.
pub const INPUTS_PREFIX: &str = "vibecheck-inputs: ";

/// `body.report` of a `simulation` evidence record (contract revision 5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub properties: Vec<PropertySummary>,
    pub regressions_replayed: u64,
    pub determinism: Determinism,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PropertySummary {
    pub name: String,
    pub runner: String,
    pub seed: String,
    pub passed: u64,
    pub discarded: u64,
    pub labels: BTreeMap<String, u64>,
    pub digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Determinism {
    pub checked_cases: u64,
    pub matched: bool,
}

impl Summary {
    /// Passing cases over every property, discarded ones left out.
    pub fn inputs(&self) -> u64 {
        self.properties.iter().map(|p| p.passed).sum()
    }
}

/// The record's numbers from a driver log alone: `(inputs, report)`.
pub fn summarize(log: &str) -> Result<(u64, Summary), String> {
    let (first, rerun) = reports_in_log(log)?;
    let s = summary(&first, rerun.as_ref());
    Ok((s.inputs(), s))
}

/// The first run's report and the same-seed rerun's, if any, from a driver
/// log alone.
pub fn reports_in_log(log: &str) -> Result<(Report, Option<Report>), String> {
    let first = report::parse(lines_in_log(log))?;
    let rerun_lines: Vec<&str> = log
        .lines()
        .filter_map(|l| l.strip_prefix(RERUN_PREFIX))
        .collect();
    let rerun = if rerun_lines.is_empty() {
        None
    } else {
        Some(report::parse(rerun_lines)?)
    };
    Ok((first, rerun))
}

pub fn summary(first: &Report, rerun: Option<&Report>) -> Summary {
    let properties = first
        .properties
        .iter()
        .map(|p| PropertySummary {
            name: p.name.clone(),
            runner: p.runner.clone(),
            seed: p.seed.clone(),
            passed: p.end.passed,
            discarded: p.end.discarded,
            labels: p.end.labels.clone(),
            digest: p.end.digest.clone(),
        })
        .collect();
    let regressions_replayed = first
        .properties
        .iter()
        .flat_map(|p| &p.regressions)
        .filter(|r| r.1 == Outcome::Pass)
        .count() as u64;
    let determinism = match rerun {
        Some(r) => determinism(first, r).0,
        None => Determinism {
            checked_cases: 0,
            matched: false,
        },
    };
    Summary {
        properties,
        regressions_replayed,
        determinism,
    }
}

/// Every property that held in the first run must appear in the rerun, end
/// with no failure, and reach exactly a checkpoint whose digest matches.
fn determinism(first: &Report, rerun: &Report) -> (Determinism, Vec<String>) {
    let mut problems = Vec::new();
    let mut checked = 0u64;
    for p in first.properties.iter().filter(|p| p.end.failed == 0) {
        let Some(r) = rerun.get(&p.name) else {
            problems.push(format!("{}: the same-seed rerun did not run it", p.name));
            continue;
        };
        if let Some(f) = r.failures.first() {
            problems.push(format!(
                "{}: the same-seed rerun failed on case {}, which passed the first time, \
                 so the property is flaky or racing; shrunk to: {}\n    {}",
                p.name, f.case, f.input, f.message
            ));
            continue;
        }
        let reached = r.end.passed + r.end.failed;
        let same = r.seed == p.seed
            && reached > 0
            && p.end.checkpoints.get(&reached) == Some(&r.end.digest);
        if same {
            checked += r.end.passed;
        } else {
            problems.push(format!(
                "{}: a rerun with seed {} did not generate the same {reached} inputs, \
                 so its failures could not be replayed or checked by anyone else",
                p.name, p.seed
            ));
        }
    }
    if first.properties.is_empty() {
        problems.push("no property ran, so there is nothing to compare".into());
    }
    let matched = problems.is_empty();
    (
        Determinism {
            checked_cases: checked,
            matched,
        },
        problems,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Amount {
    Count(u64),
    Percent(u64),
}

/// `label>=N` or `label>=N%`: at least that many passing cases carry the label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    pub label: String,
    pub at_least: Amount,
}

impl Cover {
    pub fn parse(rule: &str) -> Result<Cover, String> {
        let (label, amount) = rule
            .rsplit_once(">=")
            .ok_or_else(|| format!("cover rule {rule:?} is not label>=N or label>=N%"))?;
        let label = label.trim().to_string();
        let amount = amount.trim();
        let at_least = match amount.strip_suffix('%') {
            Some(p) => Amount::Percent(p.parse().map_err(|_| format!("bad percent in {rule:?}"))?),
            None => Amount::Count(
                amount
                    .parse()
                    .map_err(|_| format!("bad count in {rule:?}"))?,
            ),
        };
        if label.is_empty() || matches!(at_least, Amount::Percent(p) if p > 100) {
            return Err(format!("bad cover rule {rule:?}"));
        }
        Ok(Cover { label, at_least })
    }
}

/// What the driver's command line asks of a run.
#[derive(Debug, Clone)]
pub struct Requirements {
    pub base_seed: u64,
    pub min_cases: u64,
    pub max_discard_percent: u64,
    pub cover: Vec<Cover>,
    /// Properties that must run. Empty: at least one must.
    pub expect: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub summary: Summary,
    /// Empty when the run holds.
    pub problems: Vec<String>,
}

impl Verdict {
    pub fn holds(&self) -> bool {
        self.problems.is_empty()
    }
}

/// Judges a run. `runner_ok` is whether the property command exited 0.
pub fn judge(
    first: &Report,
    rerun: Option<&Report>,
    kept: &[Entry],
    req: &Requirements,
    runner_ok: bool,
) -> Verdict {
    let mut problems = Vec::new();
    let failures: usize = first.properties.iter().map(|p| p.failures.len()).sum();
    if !runner_ok && failures == 0 {
        problems.push("the property command failed without reporting a failing case".into());
    }
    if first.properties.is_empty() {
        problems.push("no property ran (does the test filter match anything?)".into());
    }
    for name in &req.expect {
        if first.get(name).is_none() {
            problems.push(format!("{name}: expected to run, but did not"));
        }
    }
    if req.cover.len() > MAX_COVER_RULES {
        problems.push(format!("more than {MAX_COVER_RULES} cover rules"));
    }
    for p in &first.properties {
        problems.extend(property_problems(p, req));
    }
    problems.extend(cover_problems(first, &req.cover));
    problems.extend(regression_problems(first, kept));
    if failures == 0 {
        match rerun {
            Some(r) => problems.extend(determinism(first, r).1),
            None => problems.push("the same-seed rerun did not happen".into()),
        }
    }
    Verdict {
        summary: summary(first, rerun),
        problems,
    }
}

fn property_problems(p: &report::PropertyRun, req: &Requirements) -> Vec<String> {
    let mut out = Vec::new();
    let want = property_seed(req.base_seed, &p.name).to_string();
    if p.seed != want {
        out.push(format!(
            "{}: ran with seed {} instead of {want}, the one derived from base seed {}",
            p.name, p.seed, req.base_seed
        ));
    }
    for f in &p.failures {
        out.push(format!(
            "{}: failed on case {} (seed {}), shrunk in {} steps to: {}\n    {}",
            p.name, f.case, f.seed, f.shrinks, f.input, f.message
        ));
    }
    if p.end.failed == 0 && p.end.passed < req.min_cases {
        out.push(format!(
            "{}: only {} cases passed, {} needed",
            p.name, p.end.passed, req.min_cases
        ));
    }
    let tried = p.end.passed + p.end.discarded;
    if tried > 0 && p.end.discarded * 100 > req.max_discard_percent * tried {
        out.push(format!(
            "{}: {} of {tried} generated inputs were thrown away, over {}%",
            p.name, p.end.discarded, req.max_discard_percent
        ));
    }
    out
}

fn cover_problems(first: &Report, rules: &[Cover]) -> Vec<String> {
    let total: u64 = first.properties.iter().map(|p| p.end.passed).sum();
    let mut out = Vec::new();
    for rule in rules {
        let got: u64 = first
            .properties
            .iter()
            .filter_map(|p| p.end.labels.get(&rule.label))
            .sum();
        let ok = match rule.at_least {
            Amount::Count(n) => got >= n,
            Amount::Percent(pct) => got * 100 >= pct * total && got > 0,
        };
        if !ok {
            let want = match rule.at_least {
                Amount::Count(n) => format!("{n}"),
                Amount::Percent(pct) => format!("{pct}% of {total}"),
            };
            out.push(format!(
                "coverage: {got} cases were labeled {:?}, at least {want} needed",
                rule.label
            ));
        }
    }
    out
}

fn regression_problems(first: &Report, kept: &[Entry]) -> Vec<String> {
    let mut out = Vec::new();
    for e in kept {
        let Some(p) = first.get(&e.property) else {
            out.push(format!(
                "kept failure {} was not replayed: {} did not run",
                e.id, e.property
            ));
            continue;
        };
        match p.regressions.iter().find(|r| r.0 == e.id) {
            Some((_, Outcome::Pass, _)) => {}
            Some((_, Outcome::Fail, m)) => out.push(format!(
                "{}: kept failure {} ({}) fails again: {}",
                e.property,
                e.id,
                e.input,
                m.as_deref().unwrap_or("no message")
            )),
            Some((_, Outcome::Discard, _)) => out.push(format!(
                "{}: kept failure {} no longer reaches the property (it is discarded), \
                 so it shows nothing",
                e.property, e.id
            )),
            None => out.push(format!(
                "{}: kept failure {} ({}) was not replayed",
                e.property, e.id, e.input
            )),
        }
    }
    for p in &first.properties {
        for (id, _, _) in &p.regressions {
            if !kept.iter().any(|e| &e.id == id && e.property == p.name) {
                out.push(format!("{}: replayed {id}, which is not kept", p.name));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prop::{run_property, Gen, Settings};
    use crate::regressions::{id_of, Entry};
    use crate::report::{parse, Line, LOG_PREFIX};

    fn report_of(runs: &[Vec<Line>]) -> Report {
        let text: Vec<String> = runs
            .iter()
            .flatten()
            .map(|l| serde_json::to_string(l).unwrap())
            .collect();
        parse(text.iter().map(String::as_str)).unwrap()
    }

    fn even(g: &mut Gen) -> Result<(), String> {
        let n = g.u64_in(0, 1000);
        g.label(if n.is_multiple_of(2) { "even" } else { "odd" });
        Ok(())
    }

    fn req(seed: u64) -> Requirements {
        Requirements {
            base_seed: seed,
            min_cases: 100,
            max_discard_percent: 50,
            cover: vec![Cover::parse("even>=30%").unwrap()],
            expect: vec!["even".into()],
        }
    }

    fn runs(seed: u64, cases: u64) -> Report {
        report_of(&[run_property("even", &Settings::new(seed, cases), &[], even)])
    }

    #[test]
    fn a_good_run_holds_and_its_log_gives_the_same_numbers() {
        let (first, rerun) = (runs(8, 1000), runs(8, 100));
        let v = judge(&first, Some(&rerun), &[], &req(8), true);
        assert!(v.holds(), "{:?}", v.problems);
        assert_eq!(v.summary.inputs(), 1000);
        assert_eq!(
            v.summary.determinism,
            Determinism {
                checked_cases: 100,
                matched: true
            }
        );
        // The log a reader sees: runner noise, report lines, rerun lines.
        let mut log = String::from("  | running 1 test\n");
        for (prefix, r) in [(LOG_PREFIX, &first), (RERUN_PREFIX, &rerun)] {
            let lines = run_property(
                "even",
                &Settings::new(8, r.properties[0].end.passed),
                &[],
                even,
            );
            for l in lines {
                log.push_str(&format!("{prefix}{}\n", serde_json::to_string(&l).unwrap()));
            }
        }
        log.push_str("vibecheck-inputs: 1000\n");
        let (inputs, summary) = summarize(&log).unwrap();
        assert_eq!((inputs, summary), (1000, v.summary));
    }

    #[test]
    fn every_way_to_show_nothing_fails() {
        let good = runs(8, 1000);
        let rerun = runs(8, 100);
        let r = req(8);
        let empty = Report::default();
        let problems = |v: Verdict| v.problems.join("\n");
        // Nothing ran, but the command exited 0 (a filter that matched nothing).
        assert!(problems(judge(&empty, Some(&empty), &[], &r, true)).contains("no property ran"));
        // Too few cases.
        let few = runs(8, 50);
        assert!(problems(judge(&few, Some(&runs(8, 10)), &[], &r, true)).contains("only 50 cases"));
        // A different seed than the one the base seed gives.
        let other = runs(9, 1000);
        assert!(problems(judge(&other, Some(&runs(9, 100)), &[], &r, true)).contains("instead of"));
        // No rerun, or a rerun that generated different inputs.
        assert!(problems(judge(&good, None, &[], &r, true)).contains("rerun did not happen"));
        let drifted = report_of(&[run_property(
            "even",
            &Settings::new(8, 100),
            &[],
            |g: &mut Gen| {
                let _ = g.u64_in(0, 999);
                Ok(())
            },
        )]);
        assert!(problems(judge(&good, Some(&drifted), &[], &r, true))
            .contains("did not generate the same"));
        // A rerun that fails where the first run passed: a flaky or racing property.
        let racy = report_of(&[run_property(
            "even",
            &Settings::new(8, 100),
            &[],
            |g: &mut Gen| {
                let n = g.u64_in(0, 1000);
                if n.is_multiple_of(2) {
                    Err(format!("{n}"))
                } else {
                    Ok(())
                }
            },
        )]);
        assert!(problems(judge(&good, Some(&racy), &[], &r, true)).contains("flaky or racing"));
        // The command failed but reported nothing.
        assert!(problems(judge(&good, Some(&rerun), &[], &r, false)).contains("without reporting"));
        // Coverage short.
        let mut strict = req(8);
        strict.cover = vec![Cover::parse("even>=90%").unwrap()];
        assert!(problems(judge(&good, Some(&rerun), &[], &strict, true)).contains("coverage"));
    }

    #[test]
    fn kept_failures_must_be_replayed_and_pass() {
        let replay = serde_json::json!({ "tape": [4] });
        let kept = Entry {
            property: "even".into(),
            id: id_of("even", &replay),
            replay,
            input: "4".into(),
            message: "old bug".into(),
            seed: "1".into(),
        };
        let (first, rerun) = (runs(8, 1000), runs(8, 100));
        let v = judge(
            &first,
            Some(&rerun),
            std::slice::from_ref(&kept),
            &req(8),
            true,
        );
        assert!(
            v.problems.iter().any(|p| p.contains("was not replayed")),
            "{:?}",
            v.problems
        );
        let with = |prop: fn(&mut Gen) -> Result<(), String>| {
            let first = report_of(&[run_property(
                "even",
                &Settings::new(8, 1000),
                std::slice::from_ref(&kept),
                prop,
            )]);
            judge(
                &first,
                Some(&rerun),
                std::slice::from_ref(&kept),
                &req(8),
                true,
            )
        };
        let v = with(even);
        assert!(v.holds(), "{:?}", v.problems);
        assert_eq!(v.summary.regressions_replayed, 1);
        let breaks_on_4 = |g: &mut Gen| {
            let n = g.u64_in(0, 1000);
            g.label(if n.is_multiple_of(2) { "even" } else { "odd" });
            if n == 4 {
                Err("four".into())
            } else {
                Ok(())
            }
        };
        assert!(with(breaks_on_4)
            .problems
            .iter()
            .any(|p| p.contains("fails again")));
    }

    #[test]
    fn a_failing_case_fails_the_run_with_its_shrunk_input() {
        let bad = |g: &mut Gen| {
            let n = g.u64_in(0, 1000);
            if n >= 500 {
                Err(format!("{n} too big"))
            } else {
                Ok(())
            }
        };
        let first = report_of(&[run_property("bad", &Settings::new(8, 1000), &[], bad)]);
        let mut r = req(8);
        r.cover.clear();
        r.expect.clear();
        let v = judge(&first, None, &[], &r, false);
        assert!(
            v.problems.iter().any(|p| p.contains("500 too big")),
            "{:?}",
            v.problems
        );
    }
}
