//! Judging one input's runs, and recomputing a whole comparison from its
//! logs. The binary and evidence readers call the same code, so a record's
//! numbers can be checked from `comparison.json` and `observations.jsonl`.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::claims::{self, Declared};
use crate::compare::{self, Difference};
use crate::config::{self, Category, CategoryDef, Normalizer, Rule};
use crate::json::{self, ObsPath};
use crate::limits;

pub const COMPARISON_SCHEMA: &str = "vibecheck/behavior-comparison/v0";

/// How one difference was judged.
#[derive(Debug, Clone, PartialEq)]
pub enum Judged {
    /// Declared by these new or reworded claims: evidence for them.
    Declared(Vec<String>),
    /// No claim declared it: a finding.
    Undeclared,
    /// It is at a part that changed between runs of the same code.
    Noisy,
}

#[derive(Debug, Clone)]
pub struct Judgment {
    pub difference: Difference,
    /// The first category whose paths (and sources) match, else the
    /// top-level part of the observation (`exit`, `stdout`, ...).
    pub category: String,
    pub judged: Judged,
}

#[derive(Debug, Clone)]
pub enum Verdict {
    /// Ran on both, every difference judged.
    Compared {
        judgments: Vec<Judgment>,
        noisy_paths: Vec<ObsPath>,
    },
    NotCompared(String),
}

/// The rules one comparison judges by.
pub struct Judge<'a> {
    pub rules: &'a [Rule],
    pub categories: &'a [Category],
    /// Claims; only the ones new or changed in this change declare.
    pub declared: &'a [Declared],
}

impl Judge<'_> {
    pub fn category_of(&self, source: &str, path: &[json::Seg]) -> String {
        for c in self.categories {
            let from = c.sources.is_empty() || c.sources.iter().any(|s| s == source);
            if from && c.paths.iter().any(|p| p.matches(path)) {
                return c.name.clone();
            }
        }
        match path.first() {
            Some(json::Seg::Key(k)) => k.clone(),
            _ => "output".into(),
        }
    }

    /// Judges one input from every run of each version, in run order. An
    /// `Err` run did not happen; the input is then not compared. Also
    /// returns the paths the noise rules ignored.
    pub fn input(
        &self,
        source: &str,
        old: Vec<Result<Value, String>>,
        new: Vec<Result<Value, String>>,
    ) -> Result<(Verdict, BTreeSet<String>), String> {
        let mut ignored = BTreeSet::new();
        let old: Result<Vec<Value>, String> = old.into_iter().collect();
        let new: Result<Vec<Value>, String> = new.into_iter().collect();
        let (mut old, mut new) = match (old, new) {
            (Err(why), _) => {
                let why = format!("the old code could not be run on it: {why}");
                return Ok((Verdict::NotCompared(why), ignored));
            }
            (_, Err(why)) => {
                let why = format!("the new code could not be run on it: {why}");
                return Ok((Verdict::NotCompared(why), ignored));
            }
            (Ok(o), Ok(n)) => (o, n),
        };
        for v in old.iter_mut().chain(new.iter_mut()) {
            for p in compare::normalize(v, self.rules)? {
                ignored.insert(json::path_text(&p));
            }
        }
        let gave_up = |runs: &[Value]| {
            runs.iter()
                .any(|v| matches!(v["exit"].as_str(), Some("timeout" | "output-too-large")))
        };
        if gave_up(&old) && gave_up(&new) {
            let why = "both versions timed out or printed too much on it".to_string();
            return Ok((Verdict::NotCompared(why), ignored));
        }
        let mut noisy_paths = compare::unstable(&old)?;
        for p in compare::unstable(&new)? {
            if !noisy_paths.contains(&p) {
                noisy_paths.push(p);
            }
        }
        let (Some(first_old), Some(first_new)) = (old.first(), new.first()) else {
            return Ok((Verdict::NotCompared("no runs".into()), ignored));
        };
        let judgments = compare::diff(first_old, first_new)?
            .into_iter()
            .map(|difference| {
                let category = self.category_of(source, &difference.path);
                let judged = if noisy_paths
                    .iter()
                    .any(|n| compare::overlaps(n, &difference.path))
                {
                    Judged::Noisy
                } else {
                    let by = claims::covering(self.declared, &category);
                    if by.is_empty() {
                        Judged::Undeclared
                    } else {
                        Judged::Declared(by)
                    }
                };
                Judgment {
                    difference,
                    category,
                    judged,
                }
            })
            .collect();
        Ok((
            Verdict::Compared {
                judgments,
                noisy_paths,
            },
            ignored,
        ))
    }
}

/// One difference that is not noise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub input_sha256: String,
    pub category: String,
    pub path: String,
}

/// What a comparison's logs show, recomputed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Recomputed {
    /// Distinct inputs that appear in the observations.
    pub inputs: usize,
    /// Ran on both versions, every run, with nothing noisy. Only these count
    /// as a comparison's `inputs`.
    pub fully_compared: usize,
    /// Ran on both, but some part changed between runs of the same code.
    pub noisy: usize,
    /// A run did not happen on one side, or both sides gave up.
    pub not_compared: usize,
    /// Inputs with at least one difference in `differences`.
    pub with_differences: usize,
    /// Every difference not at a noisy part, in input then path order.
    /// None is judged declared: which categories a claim may change is the
    /// reader's to apply.
    pub differences: Vec<Found>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Line {
    side: String,
    run: u64,
    input_sha256: String,
    source: String,
    #[serde(default)]
    observation: Option<Value>,
    #[serde(default)]
    not_run: Option<String>,
}

/// Each run of each version, by input: `[old, new]`, indexed by run.
type Grouped = BTreeMap<String, (String, [Vec<Option<Result<Value, String>>>; 2])>;

/// Recomputes the counts and differences from `comparison.json` (its
/// `repeat`, `normalizers`, `categories` and `sources`) and the text of
/// `observations.jsonl`. Fails on anything malformed: an unknown field, a
/// run out of range, a missing or repeated run, an input whose source
/// changes. A reader should reject a record when this fails or when its
/// stated numbers differ from the result.
pub fn recompute(comparison: &Value, observations: &str) -> Result<Recomputed, String> {
    if comparison["schema"] != COMPARISON_SCHEMA {
        return Err(format!("comparison: schema is not {COMPARISON_SCHEMA}"));
    }
    let repeat = comparison["repeat"]
        .as_u64()
        .filter(|r| (u64::from(limits::MIN_REPEAT)..=u64::from(limits::MAX_REPEAT)).contains(r))
        .ok_or("comparison: repeat is missing or out of range")?;
    let repeat = usize::try_from(repeat).map_err(|_| "comparison: repeat is out of range")?;
    let normalizers: Vec<Normalizer> = serde_json::from_value(comparison["normalizers"].clone())
        .map_err(|e| format!("comparison: normalizers: {e}"))?;
    let defs: Vec<CategoryDef> = serde_json::from_value(comparison["categories"].clone())
        .map_err(|e| format!("comparison: categories: {e}"))?;
    let names: Vec<&str> = comparison["sources"]
        .as_array()
        .ok_or("comparison: sources is missing")?
        .iter()
        .map(|s| s["name"].as_str().ok_or("comparison: a source has no name"))
        .collect::<Result<_, _>>()?;
    let rules = config::rules_from(&normalizers)?;
    let categories = config::categories_from(&defs, &names)?;
    let judge = Judge {
        rules: &rules,
        categories: &categories,
        declared: &[],
    };
    let (order, grouped) = group(observations, repeat, &names)?;
    let mut out = Recomputed {
        inputs: order.len(),
        fully_compared: 0,
        noisy: 0,
        not_compared: 0,
        with_differences: 0,
        differences: Vec::new(),
    };
    for sha in &order {
        let (source, sides) = grouped.get(sha).ok_or("input vanished")?;
        let take = |runs: &[Option<Result<Value, String>>]| -> Result<Vec<_>, String> {
            runs.iter()
                .map(|r| r.clone().ok_or(format!("input {sha} is missing a run")))
                .collect()
        };
        let (verdict, _) = judge.input(source, take(&sides[0])?, take(&sides[1])?)?;
        match verdict {
            Verdict::NotCompared(_) => out.not_compared += 1,
            Verdict::Compared {
                judgments,
                noisy_paths,
            } => {
                if noisy_paths.is_empty() {
                    out.fully_compared += 1;
                } else {
                    out.noisy += 1;
                }
                let before = out.differences.len();
                for j in judgments.iter().filter(|j| j.judged != Judged::Noisy) {
                    out.differences.push(Found {
                        input_sha256: sha.clone(),
                        category: j.category.clone(),
                        path: json::path_text(&j.difference.path),
                    });
                }
                out.with_differences += usize::from(out.differences.len() > before);
            }
        }
    }
    Ok(out)
}

/// Groups observation lines by input, in the order inputs first appear.
fn group(text: &str, repeat: usize, sources: &[&str]) -> Result<(Vec<String>, Grouped), String> {
    let max_lines = limits::MAX_INPUTS * 2 * limits::MAX_REPEAT as usize;
    let mut order: Vec<String> = Vec::new();
    let mut grouped: Grouped = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        if n >= max_lines {
            return Err(format!("observations: more than {max_lines} lines"));
        }
        let at = |why: &str| format!("observations line {}: {why}", n + 1);
        let l: Line = serde_json::from_str(line).map_err(|e| at(&e.to_string()))?;
        let side = match l.side.as_str() {
            "old" => 0,
            "new" => 1,
            _ => return Err(at("side must be old or new")),
        };
        let run = usize::try_from(l.run)
            .ok()
            .filter(|r| (1..=repeat).contains(r))
            .ok_or_else(|| at("run is out of range"))?
            - 1;
        let hex = l.input_sha256.len() == 64
            && l.input_sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
        if !hex || !sources.contains(&l.source.as_str()) {
            return Err(at("bad input_sha256 or unknown source"));
        }
        let result = match (l.observation, l.not_run) {
            (Some(v), None) => Ok(v),
            (None, Some(why)) => Err(why),
            _ => return Err(at("needs exactly one of observation and not_run")),
        };
        let entry = grouped.entry(l.input_sha256.clone()).or_insert_with(|| {
            order.push(l.input_sha256.clone());
            (l.source.clone(), [vec![None; repeat], vec![None; repeat]])
        });
        if entry.0 != l.source {
            return Err(at("the input's source changed"));
        }
        let slot = &mut entry.1[side][run];
        if slot.is_some() {
            return Err(at("this run is listed twice"));
        }
        *slot = Some(result);
    }
    if order.len() > limits::MAX_INPUTS {
        return Err(format!(
            "observations: more than {} inputs",
            limits::MAX_INPUTS
        ));
    }
    Ok((order, grouped))
}
