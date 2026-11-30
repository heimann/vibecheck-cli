//! The claim graph at one tree: which evidence counts for each claim, and
//! each claim's state. The state itself comes from the proved functions in
//! `vibecheck-gate-decide`; this module only gathers the facts.

use serde::Serialize;
use vibecheck_gate_decide::{own_state, with_needs, ClaimFacts, ClaimState};

use crate::claims::Defined as Claim;
use crate::evidence::{Outcome, Valid, NP_FORGED};
use crate::load::OldCase;
use crate::policy::{Policy, Reuse};
use crate::strength::{Strength, Trust};
use crate::traits::Entry;

/// A record that counted toward a claim, as shown to people.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Counted {
    pub record: String,
    pub kind: String,
    pub outcome: String,
    pub strength: Option<String>,
    pub trust: String,
    pub origin: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ClaimView {
    pub id: String,
    pub says: String,
    pub state: String,
    pub claim_sha256: String,
    pub deps_sha256: String,
    /// Every label it must carry: its own required_strength and the policy's rules.
    pub required: Vec<String>,
    /// The lowest trust counted for it.
    pub trust_needed: String,
    pub needs: Vec<String>,
    pub counted: Vec<Counted>,
    /// What is still missing, in plain words. Empty when it holds.
    pub missing: Vec<String>,
    pub not_proven: Vec<String>,
}

pub fn state_str(s: ClaimState) -> &'static str {
    match s {
        ClaimState::Holds => "holds",
        ClaimState::Weak => "weak",
        ClaimState::Broken => "broken",
        ClaimState::Stale => "stale",
        ClaimState::Unproven => "unproven",
        ClaimState::Blocked => "blocked",
    }
}

/// What the policy asks of one claim, given the files it depends on.
struct Asks {
    labels: Vec<Strength>,
    trust: Trust,
}

fn asks(policy: &Policy, claim: &Claim, files: &[Entry]) -> Asks {
    let mut labels = vec![claim.def.required_strength];
    let mut trust = policy.trust;
    for rule in &policy.rules {
        let hit = files
            .iter()
            .any(|f| claim.covers(&f.path) && rule.paths.iter().any(|p| p.matches(&f.path)));
        if hit {
            labels.extend(rule.require.iter().copied());
            trust = trust.max(rule.trust.unwrap_or(trust));
        }
    }
    labels.sort();
    labels.dedup();
    Asks { labels, trust }
}

/// Whether a record is about this claim, as defined here, at this code.
/// Holding evidence must also be at the exact tree when the policy says so,
/// and runtime and probe evidence holds only for the tree that was running. Broken
/// evidence counts wherever the claim and its dependencies are the same:
/// the same code broke.
fn about(claim: &Claim, deps: &str, r: &Valid) -> bool {
    if r.claim_id != claim.id() || r.claim_sha256 != claim.claim_sha256 || r.deps_sha256 != deps {
        return false;
    }
    if r.kind == "test" {
        let fails = r.test_fails_with.as_deref();
        let same_fails = fails.is_none() || fails == claim.def.fails_with();
        return claim.def.test.is_some()
            && r.test_command.as_deref() == Some(claim.def.run())
            && same_fails;
    }
    true
}

fn demote(r: &Valid, outcome: Outcome) -> Valid {
    Valid {
        outcome,
        strength: None,
        ..r.clone()
    }
}

/// What a record about this claim says once the claim's own tables are
/// applied. `None`: it does not count for this claim at all.
fn judged(claim: &Claim, r: &Valid) -> Option<Valid> {
    let def = &claim.def;
    match r.kind.as_str() {
        "comparison" => {
            // Only categories the claim declares may differ; with no
            // `[claim.compare]`, none may.
            let declared = def
                .compare
                .as_ref()
                .map(|c| c.declared.as_slice())
                .unwrap_or_default();
            if r.categories.iter().any(|c| !declared.contains(c)) {
                return Some(demote(r, Outcome::Broken));
            }
        }
        "runtime" if r.outcome != Outcome::Broken => {
            // A violation from anywhere breaks the claim; holding counts
            // only from the claim's environment, with enough observations
            // under its current wording and every probe it lists reporting.
            let (env, min, probes) = match &def.runtime {
                Some(rt) => (
                    rt.environment.as_str(),
                    rt.min_observations.max(1),
                    rt.probes.as_slice(),
                ),
                None => (crate::evidence::PRODUCTION, 1, &[][..]),
            };
            if r.environment.as_deref() != Some(env) {
                return None;
            }
            let thin = r.observed_as_worded < min || probes.iter().any(|p| !r.probes.contains(p));
            if thin && r.outcome == Outcome::Holds {
                return Some(demote(r, Outcome::Inconclusive));
            }
        }
        "review" if r.outcome == Outcome::Holds => {
            // Breaks outside `[claim.review] mutate` say nothing about the
            // code the claim limits review to.
            if let Some(rv) = &def.review {
                let inside = |p: &String| {
                    rv.mutate
                        .iter()
                        .any(|m| m == "**" || crate::claims::path_matches(m, p))
                };
                if !r.mutant_paths.iter().all(inside) {
                    return Some(demote(r, Outcome::Inconclusive));
                }
            }
        }
        _ => {}
    }
    Some(r.clone())
}

fn holds_here(policy: &Policy, tree: &str, r: &Valid) -> bool {
    // Runtime and probe evidence is about the code that was running.
    let exact = policy.reuse == Reuse::Tree || r.kind == "runtime" || r.kind == "probe";
    r.outcome == Outcome::Holds && (!exact || r.tree_hash == tree)
}

fn counted(r: &Valid) -> Counted {
    Counted {
        record: r.record_sha256.clone(),
        kind: r.kind.clone(),
        outcome: r.outcome.as_str().to_string(),
        strength: r.strength.map(|s| s.as_str().to_string()),
        trust: r.trust.as_str().to_string(),
        origin: r.origin.clone(),
    }
}

struct One {
    facts: ClaimFacts,
    view: ClaimView,
    /// Still held only for its old cases after fresh evidence is counted.
    old_cases: bool,
}

/// The reason, in plain words, a claim that held only for its old cases is
/// not ready.
pub const OLD_CASES_MISSING: &str = "evidence about this change: it touched code this claim \
    depends on and only the claim's existing test cases ran, which says nothing about the new \
    code (old_cases_only); add a test case that covers the change, or other evidence at this code";

/// Not proven when a review, not a new test, cleared an old-cases flag.
pub const NP_REVIEW_CLEARED: &str = "that the deliberate breaks the review tried in the changed \
    files cover every line this change added";

/// Evidence about the change itself, for one flag: a test of this claim
/// shown against the same base (it failed there and passes here), or a
/// review whose deliberate breaks in a file this change touched were all
/// caught by the claim's tests.
fn shown_against(r: &Valid, oc: &OldCase) -> bool {
    r.kind == "test"
        && r.strength.is_some_and(|s| s.meets(Strength::Shown))
        && r.base_commit.as_deref() == Some(oc.base_commit.as_str())
}

fn reviewed_in(r: &Valid, oc: &OldCase) -> bool {
    r.kind == "review" && r.killed_paths.iter().any(|p| oc.touched.contains(p))
}

/// Whether fresh evidence clears every old-cases flag on this claim, and
/// whether a review was needed for it.
fn cleared(flags: &[&OldCase], fresh: &[&Valid]) -> (bool, bool) {
    if flags.is_empty() {
        return (false, false);
    }
    let by_test = flags
        .iter()
        .all(|oc| fresh.iter().any(|r| shown_against(r, oc)));
    let any = flags.iter().all(|oc| {
        fresh
            .iter()
            .any(|r| shown_against(r, oc) || reviewed_in(r, oc))
    });
    (any, any && !by_test)
}

/// Each required label no trusted record carries, in plain words. When
/// `weaker` records carry the label below the trust asked for, it says the
/// way out, since more runs that leave the claim alone do not reach it.
fn unmet(
    ask: &Asks,
    trusted: &[&Valid],
    weaker: &[&Valid],
    label_of: impl Fn(&Valid) -> Option<Strength>,
) -> Vec<String> {
    let mut missing = Vec::new();
    for label in &ask.labels {
        let carries = |r: &&&Valid| label_of(r).is_some_and(|s| s.meets(*label));
        if trusted.iter().any(|r| carries(&r)) {
            continue;
        }
        // Re-run trust comes only from a ledger receipt for the record
        // itself; say so, since a ledger that re-ran the run bundle can
        // still leave its records' receipts at countersigned.
        let how = if ask.trust.as_str() == "re-run" {
            " (a record counts as re-run only when its own ledger receipt lists re_ran; \
             a re-run of the run's bundle alone does not)"
        } else {
            ""
        };
        let mut line = format!(
            "evidence that {} ({}), at least {}{how}",
            label.plain(),
            label.as_str(),
            ask.trust.as_str()
        );
        if let Some(best) = weaker.iter().filter(carries).map(|r| r.trust).max() {
            line.push_str(&below_trust(*label, best, ask.trust));
        }
        missing.push(line);
    }
    missing
}

/// How to raise `label` evidence that is only `has` to `wants`.
fn below_trust(label: Strength, has: Trust, wants: Trust) -> String {
    let submit = match wants {
        Trust::ReRun => "submit that run with --wait to a pinned ledger that re-runs evidence",
        _ => "submit that run to a pinned ledger",
    };
    let again = if label == Strength::Shown {
        "; a later run that leaves the claim alone only checks it, so waiting will not \
         help: show the claim again with vibecheck verify --base <a commit from before the \
         claim existed> and "
    } else {
        ": produce it again and "
    };
    format!(
        "; the {} evidence here is only {}{again}{submit}",
        label.as_str(),
        has.as_str()
    )
}

fn one(
    policy: &Policy,
    claim: &Claim,
    files: &[Entry],
    tree: &str,
    records: &[Valid],
    flags: &[&OldCase],
) -> One {
    let deps = claim.deps_sha256(files);
    let ask = asks(policy, claim, files);
    let adjusted: Vec<Valid> = records
        .iter()
        .filter(|r| about(claim, &deps, r))
        .filter_map(|r| judged(claim, r))
        .collect();
    let mine: Vec<&Valid> = adjusted.iter().collect();
    let broken: Vec<&Valid> = mine
        .iter()
        .copied()
        .filter(|r| r.outcome == Outcome::Broken)
        .collect();
    let holding: Vec<&Valid> = mine
        .iter()
        .copied()
        .filter(|r| holds_here(policy, tree, r))
        .collect();
    let (fresh, weaker): (Vec<&Valid>, Vec<&Valid>) =
        holding.iter().copied().partition(|r| r.trust >= ask.trust);
    // The run bundle says this change touched the claim's code and only
    // its old test cases ran, so a passing test proves nothing about the
    // change: it counts toward no label, unless fresh evidence about the
    // change clears the flag. Other kinds still count.
    let (clear, by_review) = cleared(flags, &fresh);
    let old_cases = !flags.is_empty() && !clear;
    let trusted: Vec<&Valid> = fresh
        .iter()
        .copied()
        // A probe of the running app says nothing about lines this change
        // added either, so it never clears the flag (contract 9).
        .filter(|r| !(old_cases && (r.kind == "test" || r.kind == "probe")))
        .collect();
    // A review that caught every break in the changed code shows the
    // claim's passing test covers it: that test then counts as shown.
    let label_of = move |r: &Valid| match r.strength {
        Some(Strength::Checked) if by_review && r.kind == "test" => Some(Strength::Shown),
        s => s,
    };
    let weaker: Vec<&Valid> = weaker
        .into_iter()
        .filter(|r| !(old_cases && (r.kind == "test" || r.kind == "probe")))
        .collect();
    let mut missing = unmet(&ask, &trusted, &weaker, label_of);
    if old_cases && !missing.is_empty() {
        missing.insert(0, OLD_CASES_MISSING.to_string());
    }
    for r in &broken {
        missing.push(format!(
            "a fix: {} evidence ({}) says it does not hold",
            r.kind, r.origin
        ));
    }
    let other = records.iter().any(|r| r.claim_id == claim.id()) && mine.is_empty();
    let facts = ClaimFacts {
        broken: !broken.is_empty(),
        labels_met: missing.is_empty(),
        any_holding: !holding.is_empty(),
        any_other_evidence: other,
    };
    let shown: Vec<&Valid> = if broken.is_empty() { holding } else { broken };
    let mut view = view(claim, deps, ask, shown, missing);
    if by_review {
        view.not_proven.push(NP_REVIEW_CLEARED.to_string());
    }
    One {
        facts,
        view,
        old_cases,
    }
}

fn view(
    claim: &Claim,
    deps: String,
    ask: Asks,
    shown: Vec<&Valid>,
    missing: Vec<String>,
) -> ClaimView {
    let mut not_proven: Vec<String> = Vec::new();
    for r in &shown {
        for line in &r.not_proven {
            if !not_proven.contains(line) {
                not_proven.push(line.clone());
            }
        }
    }
    if shown.is_empty() {
        not_proven.push(NP_FORGED.to_string());
    }
    if claim.def.narrowed() {
        not_proven.push("that depends_on lists everything it depends on".to_string());
    }
    ClaimView {
        id: claim.id().to_string(),
        says: claim.def.says.clone(),
        state: String::new(),
        claim_sha256: claim.claim_sha256.clone(),
        deps_sha256: deps,
        required: ask.labels.iter().map(|s| s.as_str().to_string()).collect(),
        trust_needed: ask.trust.as_str().to_string(),
        needs: claim.def.needs.clone(),
        counted: shown.into_iter().map(counted).collect(),
        missing,
        not_proven,
    }
}

/// Every claim's state at this tree.
pub fn evaluate(
    policy: &Policy,
    claims: &[Claim],
    files: &[Entry],
    tree: &str,
    records: &[Valid],
) -> (Vec<ClaimState>, Vec<ClaimView>) {
    evaluate_flagged(policy, claims, files, tree, records, &[])
}

/// Every claim's state at this tree, where the run bundle says the claims
/// in `old_cases` held only for their old test cases. Such a claim is not
/// ready unless evidence other than its test meets every label; it is
/// weak to the proved decision and shown as `old_cases_only`.
pub fn evaluate_flagged(
    policy: &Policy,
    claims: &[Claim],
    files: &[Entry],
    tree: &str,
    records: &[Valid],
    old_cases: &[String],
) -> (Vec<ClaimState>, Vec<ClaimView>) {
    // Ids alone name no base and no touched files, so nothing clears them.
    let flags: Vec<OldCase> = old_cases
        .iter()
        .map(|id| OldCase {
            id: id.clone(),
            base_commit: String::new(),
            touched: Vec::new(),
        })
        .collect();
    evaluate_old_cases(policy, claims, files, tree, records, &flags)
}

/// Every claim's state at this tree, given each claim a passing bundle says
/// held only for its old cases. Such a claim is not ready unless fresh
/// evidence about the change clears it, or evidence other than its test
/// meets every label; it is weak to the proved decision and shown as
/// `old_cases_only`.
pub fn evaluate_old_cases(
    policy: &Policy,
    claims: &[Claim],
    files: &[Entry],
    tree: &str,
    records: &[Valid],
    old_cases: &[OldCase],
) -> (Vec<ClaimState>, Vec<ClaimView>) {
    let mut own = Vec::with_capacity(claims.len());
    let mut views = Vec::with_capacity(claims.len());
    let mut flagged = Vec::with_capacity(claims.len());
    for c in claims {
        let mine: Vec<&OldCase> = old_cases.iter().filter(|o| o.id == c.id()).collect();
        let o = one(policy, c, files, tree, records, &mine);
        flagged.push(o.old_cases && o.facts.any_holding && !o.facts.broken && !o.facts.labels_met);
        own.push(own_state(o.facts));
        views.push(o.view);
    }
    let needs: Vec<Vec<usize>> = claims
        .iter()
        .map(|c| {
            c.def
                .needs
                .iter()
                .filter_map(|n| claims.iter().position(|o| o.id() == n))
                .collect()
        })
        .collect();
    let states = with_needs(&own, &needs);
    for (i, v) in views.iter_mut().enumerate() {
        v.state = state_str(states[i]).to_string();
        if flagged[i] && states[i] == ClaimState::Weak {
            v.state = vibecheck_core::bundle::OLD_CASES_ONLY.to_string();
        }
        if states[i] == ClaimState::Blocked {
            v.missing.push(format!(
                "every claim it needs to hold: {}",
                v.needs.join(", ")
            ));
        }
    }
    (states, views)
}
