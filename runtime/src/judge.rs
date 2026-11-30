//! Turns verified observations into one result per claim. Any violation,
//! however it was recorded, contradicts the claim; only checks made by code
//! that words the claim as it is worded now count towards it holding.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use crate::claims::{Claim, ClaimsFile};
use crate::evidence::{self, Observation, Verified};

pub const PRODUCTION: &str = "production";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Standing {
    /// No accepted observation of it at all.
    NotObserved,
    /// Observed, but too few checks as worded now, or a probe never reported.
    NotEnough,
    /// Enough checks as worded now, every probe reported, none violated.
    Holding,
    /// At least one check did not hold.
    Contradicted,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Release {
    pub source_dirty: bool,
    pub checked: u64,
    pub violated: u64,
}

/// Everything the accepted files say about one claim in one environment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Seen {
    pub observations: u64,
    pub checked: u64,
    pub violated: u64,
    /// Checks made by code whose wording of the claim matches the file's.
    pub checked_as_worded: u64,
    /// Observations made by code that worded the claim differently.
    pub reworded: u64,
    pub releases: BTreeMap<String, Release>,
    pub probes_reported: BTreeSet<String>,
    pub probes_missing: Vec<String>,
    /// Ids of the app's observations that recorded a violation; the app
    /// never rewrites a row, so a new id is a new violation.
    pub violation_ids: BTreeSet<u64>,
    pub first_ms: u64,
    pub last_ms: u64,
    pub signed_by: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClaimResult {
    pub id: String,
    pub says: String,
    pub min_checks: u64,
    /// The environment whose evidence can make it hold.
    pub environment: String,
    pub standing: Standing,
    /// The environment whose evidence decided the standing, if any.
    pub decided_by: Option<String>,
    pub environments: BTreeMap<String, Seen>,
    pub not_covered: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileResult {
    pub name: String,
    pub sha256: String,
    pub accepted: bool,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub files: Vec<FileResult>,
    pub claims: Vec<ClaimResult>,
    /// Problems that make the evidence untrustworthy as a whole.
    pub problems: Vec<String>,
}

impl Report {
    /// Clean only when nothing was contradicted, refused, or inconsistent.
    pub fn clean(&self) -> bool {
        self.problems.is_empty()
            && self.files.iter().all(|f| f.accepted)
            && self
                .claims
                .iter()
                .all(|c| c.standing != Standing::Contradicted)
    }
}

/// One accepted observation, with whether every file carrying it worded the
/// claim as the claims file does.
struct Kept {
    obs: Observation,
    as_worded: bool,
    key_id: String,
}

pub fn judge(claims: &ClaimsFile, files: &[(String, Vec<u8>)]) -> Report {
    judge_where(claims, files, &|_| true)
}

/// As `judge`, counting only the observations `include` accepts; every file
/// is still checked whole.
pub fn judge_where(
    claims: &ClaimsFile,
    files: &[(String, Vec<u8>)],
    include: &dyn Fn(&Observation) -> bool,
) -> Report {
    let mut results = Vec::new();
    let mut kept: BTreeMap<(String, u64), Kept> = BTreeMap::new();
    let mut problems = Vec::new();
    for (name, bytes) in files {
        let sha256 = evidence::file_id(bytes);
        match evidence::verify(claims, bytes) {
            Ok(v) => {
                let detail = summary(&v);
                keep(claims, &v, include, &mut kept, &mut problems, name);
                results.push(FileResult {
                    name: name.clone(),
                    sha256,
                    accepted: true,
                    detail,
                });
            }
            Err(detail) => {
                results.push(FileResult {
                    name: name.clone(),
                    sha256,
                    accepted: false,
                    detail,
                });
            }
        }
    }
    let known: BTreeSet<&str> = claims.claims.iter().map(|c| c.id.as_str()).collect();
    for unknown in kept
        .values()
        .map(|k| k.obs.claim.as_str())
        .filter(|id| !known.contains(id))
        .collect::<BTreeSet<_>>()
    {
        problems.push(format!(
            "the app observes {unknown:?}, which claims.toml gives no runtime settings"
        ));
    }
    let claim_results = claims.claims.iter().map(|c| decide(c, &kept)).collect();
    Report {
        files: results,
        claims: claim_results,
        problems,
    }
}

fn summary(v: &Verified) -> String {
    format!(
        "{} observations from {}, signed by {}",
        v.payload.observations.len(),
        v.payload.environment,
        &v.key_id[..12]
    )
}

/// The same row may arrive in several overlapping exports; it counts once.
/// The same id with different contents means the evidence is inconsistent.
fn keep(
    claims: &ClaimsFile,
    v: &Verified,
    include: &dyn Fn(&Observation) -> bool,
    kept: &mut BTreeMap<(String, u64), Kept>,
    problems: &mut Vec<String>,
    name: &str,
) {
    for obs in v.payload.observations.iter().filter(|o| include(o)) {
        let current = claims.claims.iter().find(|c| c.id == obs.claim);
        let as_worded = current.is_some_and(|c| v.payload.claims.get(&c.id) == Some(&c.says));
        let key = (obs.environment.clone(), obs.id);
        match kept.get_mut(&key) {
            Some(k) if k.obs == *obs => k.as_worded &= as_worded,
            Some(_) => problems.push(format!(
                "{name}: observation {} in {} differs from an earlier file's",
                obs.id, obs.environment
            )),
            None => {
                kept.insert(
                    key,
                    Kept {
                        obs: obs.clone(),
                        as_worded,
                        key_id: v.key_id.clone(),
                    },
                );
            }
        }
    }
}

fn decide(claim: &Claim, kept: &BTreeMap<(String, u64), Kept>) -> ClaimResult {
    let mut environments: BTreeMap<String, Seen> = BTreeMap::new();
    for k in kept.values().filter(|k| k.obs.claim == claim.id) {
        add(
            environments.entry(k.obs.environment.clone()).or_default(),
            k,
        );
    }
    for seen in environments.values_mut() {
        seen.probes_missing = claim
            .probes
            .iter()
            .filter(|p| !seen.probes_reported.contains(*p))
            .cloned()
            .collect();
    }
    let (standing, decided_by) = standing(claim, &environments);
    ClaimResult {
        id: claim.id.clone(),
        says: claim.says.clone(),
        min_checks: claim.min_checks,
        environment: claim.environment.clone(),
        standing,
        decided_by,
        environments,
        not_covered: claim.not_covered.clone(),
    }
}

fn add(seen: &mut Seen, k: &Kept) {
    let o = &k.obs;
    let first = seen.observations == 0;
    seen.observations = seen.observations.saturating_add(1);
    seen.checked = seen.checked.saturating_add(o.checked);
    seen.violated = seen.violated.saturating_add(o.violated);
    if o.violated > 0 {
        seen.violation_ids.insert(o.id);
    }
    if k.as_worded {
        seen.checked_as_worded = seen.checked_as_worded.saturating_add(o.checked);
        seen.probes_reported.insert(o.probe.clone());
    } else {
        seen.reworded = seen.reworded.saturating_add(1);
    }
    let release = seen.releases.entry(o.release.clone()).or_default();
    release.source_dirty |= o.source_dirty;
    release.checked = release.checked.saturating_add(o.checked);
    release.violated = release.violated.saturating_add(o.violated);
    seen.first_ms = if first {
        o.from_ms
    } else {
        seen.first_ms.min(o.from_ms)
    };
    seen.last_ms = seen.last_ms.max(o.to_ms);
    seen.signed_by.insert(k.key_id.clone());
}

/// A contradiction anywhere decides. Otherwise the claim's environment
/// decides whenever it reported at all, so local evidence never stands in
/// for it; without it the best other environment decides and is named.
fn standing(claim: &Claim, envs: &BTreeMap<String, Seen>) -> (Standing, Option<String>) {
    if let Some((env, _)) = envs.iter().find(|(_, s)| s.violated > 0) {
        return (Standing::Contradicted, Some(env.clone()));
    }
    let level = |s: &Seen| {
        if s.checked_as_worded >= claim.min_checks && s.probes_missing.is_empty() {
            Standing::Holding
        } else {
            Standing::NotEnough
        }
    };
    if let Some(s) = envs.get(&claim.environment) {
        return (level(s), Some(claim.environment.clone()));
    }
    envs.iter()
        .map(|(env, s)| (level(s), env))
        .max()
        .map_or((Standing::NotObserved, None), |(l, env)| {
            (l, Some(env.clone()))
        })
}
