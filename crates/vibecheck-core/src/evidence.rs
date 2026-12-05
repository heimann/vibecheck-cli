//! Evidence records (`vibecheck/evidence/v1`, the contract), checked from
//! their bytes, their logs and an optional ledger receipt alone. A record
//! counts only if its producer signature covers exactly what was parsed,
//! every log hashes to what it says, and its outcome and strength follow
//! from its body by the contract's rules. The producer's own labels are
//! never trusted. A receipt only ever raises trust, and only from a ledger
//! key the owner pinned.
//!
//! The one checker every reader shares: verify, the gate, the audit pack
//! and the ledger. Written by the gate thread, moved here so their rules
//! cannot drift apart.

use std::collections::BTreeMap;

use crate::bundle::{canonical_bytes, signing_bytes, Signature, StepRecord};
use crate::claims::Strength;
use crate::digest::{is_git_oid, is_lower_hex, sha256_hex};
use crate::keys::{decode_public_key, encode_public_key, verify, TrustedKey};
use crate::limits::{
    MAX_DIFFERENCES, MAX_GUIDE_STOPS, MAX_GUIDE_STOP_CLAIMS, MAX_GUIDE_SUMMARY_CHARS,
    MAX_GUIDE_TITLE_CHARS, MAX_GUIDE_WHY_CHARS, MAX_LOGS_PER_RECORD, MAX_MUTANTS, MAX_MUTANT_LINE,
    MAX_NOT_PROVEN, MAX_PATH_BYTES, MAX_PROBE_CHECKS, MAX_RECORD_BYTES, MAX_SAMPLES,
    MAX_TEXT_BYTES,
};
use crate::receipt;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::verdict::{names_a_failure, verdict, Ended};

pub const SCHEMA: &str = "vibecheck/evidence/v1";
pub const RECORD_FILE: &str = "record.json";
/// Where `vibecheck evidence retire` moves a record:
/// `.vibecheck/retired/<claim>/<sha>/`, with its reason in `RETIRED_FILE`.
/// Nothing counts a retired record as holding; one that says broken still
/// counts as broken.
pub const RETIRED_DIR: &str = ".vibecheck/retired";
pub const RETIRED_FILE: &str = "retired.txt";

pub const NP_MEANING: &str = "that the sentence and the evidence mean the same thing";
pub const NP_FORGED: &str =
    "that the record was not forged by something holding the producer's key";
pub const NP_HERMETIC: &str = "that the environment was hermetic";
pub const NP_PROOF: &str = "that this command checks a proof of the sentence";
pub const NP_PINNED: &str = "that the pinned statement means the sentence (a person read it)";
pub const NP_CHECKER: &str = "that the proof checker, its solver and the compiler are correct";
pub const NP_MUTANTS: &str = "that the mutants tried are the ones that matter";
/// Needed on a review whose caught breaks include one whose log shows only
/// that the test exited non-zero, with no test runner's failure summary.
pub const NP_EXIT_ONLY: &str = "which assertion caught a break where only the test's exit code shows it failed; its log does not say";
/// Required in `not_proven` when a review body carries a guide.
pub const NP_GUIDE: &str = "that the guide reads the change rightly: it is the reviewer's own words, and no outcome counts it";
pub const NP_WINDOW: &str = "behavior outside the observed window and traffic";
pub const NP_CALLED: &str = "behavior of code the comparison did not call";
pub const NP_DEPLOYED: &str = "that the app it probed was running the commit it reported";
pub const NP_UNTRIED: &str = "behavior the probe did not try";
pub const NP_RECOGNIZED: &str =
    "that the app did not recognize the prober and behave differently for it";
pub const NP_NOT_PRODUCTION: &str = "that the app behaves this way in production";
pub const PRODUCTION: &str = "production";

/// Lines of a probe transcript that carry its facts start at column 0 with
/// one of these; every byte the app sent is indented, so it can never write
/// one of them.
pub const PROBE_EXCHANGE: &str = "vibecheck-probe-exchange: ";
pub const PROBE_CHECK: &str = "vibecheck-probe-check: ";
pub const PROBE_COULD_NOT_RUN: &str = "vibecheck-probe-could-not-run: ";

pub fn parse_strength(s: &str) -> Result<Strength, String> {
    serde_json::from_value(serde_json::Value::String(s.to_string()))
        .map_err(|_| format!("unknown strength {s:?}"))
}

/// How far a record can be relied on by someone who does not trust its producer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Trust {
    /// Only the producer signed it, and the producer may be the authoring agent.
    #[serde(rename = "self-signed")]
    SelfSigned,
    /// A ledger key the owner pinned checked and countersigned it.
    #[serde(rename = "countersigned")]
    Countersigned,
    /// A pinned ledger ran the evidence again itself.
    #[serde(rename = "re-run")]
    ReRun,
}

impl Trust {
    pub fn parse(s: &str) -> Result<Trust, String> {
        match s {
            "self-signed" => Ok(Trust::SelfSigned),
            "countersigned" => Ok(Trust::Countersigned),
            "re-run" => Ok(Trust::ReRun),
            _ => Err(format!(
                "unknown trust level {s:?}; use self-signed, countersigned or re-run"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Trust::SelfSigned => "self-signed",
            Trust::Countersigned => "countersigned",
            Trust::ReRun => "re-run",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: String,
    pub kind: String,
    pub claim: ClaimRef,
    pub subject: Subject,
    pub outcome: String,
    pub strength: Option<String>,
    pub produced_by: ProducedBy,
    pub produced_at: String,
    pub body: Value,
    pub logs: Vec<LogRef>,
    pub not_proven: Vec<String>,
    /// The signed-in session that made it, if any (`session::Block`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<crate::session::Block>,
    pub signature: Signature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimRef {
    pub id: String,
    pub claim_sha256: String,
    pub says: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subject {
    pub repo: String,
    pub commit: String,
    pub tree_hash: String,
    pub base_commit: Option<String>,
    pub deps_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProducedBy {
    pub role: String,
    pub tool: String,
    pub session: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogRef {
    pub path: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestBody {
    pub after: StepRecord,
    pub before: Option<StepRecord>,
    pub fails_with: Option<String>,
    pub matched_line: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SimulationBody {
    pub after: StepRecord,
    pub inputs: u64,
    pub report: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComparisonBody {
    pub inputs: u64,
    pub called: Vec<String>,
    pub differences: Vec<Difference>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Difference {
    pub input_sha256: String,
    pub category: String,
    pub declared: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MutantResult {
    Killed,
    Survived,
    Unclear,
    DidNotBuild,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mutant {
    pub path: String,
    /// The broken line: 1-based, in the head version of `path`. Absent in
    /// records written before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u64>,
    pub description: String,
    pub patch_sha256: String,
    pub result: MutantResult,
    pub killed_by: Option<String>,
    pub log_path: String,
    pub log_sha256: String,
    /// How the test run with this break in place ended. Required when the
    /// body states its clean run, absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<MutantEnded>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MutantEnded {
    /// `null` when a signal ended it.
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    /// Whether the run left a tracked file other than the broken one changed.
    pub changed_tracked: bool,
}

/// The claim's test run with no break in place, which each break's run is
/// judged against.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanRun {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub log_path: String,
    pub log_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewBody {
    pub mutants: Vec<Mutant>,
    pub author_session: Option<String>,
    pub reviewer_session: Option<String>,
    pub same_session: bool,
    pub reviewer_notes: Vec<String>,
    /// When present, every break's result is recomputed from its log and
    /// this run's log. When absent (records written before it existed), no
    /// break's `killed` label is believed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean: Option<CleanRun>,
    /// The author's run bundle for the reviewed commit, kept as one of the
    /// record's logs, so a reader can verify the author's session from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_bundle: Option<AuthorBundle>,
    /// The reviewer's guided reading of the change. Its words, not proof:
    /// it is checked for shape and never counts toward outcome or strength.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<Guide>,
}

/// A short walk through the change, written by the reviewing agent and
/// signed into each record of its review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guide {
    /// Why the change matters, in a few sentences.
    pub summary: String,
    pub stops: Vec<GuideStop>,
}

/// One part of the change: where it is, what it does, and which claims
/// cover it. No claims means nothing covers it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuideStop {
    /// A path in the repo, which the reviewed change touched.
    pub path: String,
    /// 1-based and inclusive, in the reviewed commit's version of `path`.
    pub start_line: u64,
    pub end_line: u64,
    pub title: String,
    pub why: String,
    pub claims: Vec<String>,
}

/// The guide's shape and bounds (`limits.rs`). What a record alone cannot
/// show, that each path was touched and each claim exists, the reviewer
/// checks against the change before it signs.
pub fn check_guide(g: &Guide) -> Result<(), String> {
    let text = |s: &str, max: usize| !s.trim().is_empty() && s.chars().count() <= max;
    if !text(&g.summary, MAX_GUIDE_SUMMARY_CHARS) {
        return Err(format!(
            "review guide summary must be 1 to {MAX_GUIDE_SUMMARY_CHARS} characters"
        ));
    }
    if g.stops.is_empty() || g.stops.len() > MAX_GUIDE_STOPS {
        return Err(format!(
            "review guide must have 1 to {MAX_GUIDE_STOPS} stops"
        ));
    }
    for st in &g.stops {
        let path_ok = !st.path.is_empty()
            && st.path.len() <= MAX_PATH_BYTES
            && !st.path.starts_with('/')
            && st
                .path
                .split('/')
                .all(|seg| !seg.is_empty() && seg != "." && seg != "..");
        if !path_ok {
            return Err(format!(
                "review guide stop path {:?} is not a repo path",
                st.path
            ));
        }
        if st.start_line == 0 || st.start_line > st.end_line || st.end_line > MAX_MUTANT_LINE {
            return Err(format!(
                "review guide stop in {} needs lines 1 to {MAX_MUTANT_LINE} with start_line <= end_line",
                st.path
            ));
        }
        if !text(&st.title, MAX_GUIDE_TITLE_CHARS) || !text(&st.why, MAX_GUIDE_WHY_CHARS) {
            return Err(format!(
                "review guide stop in {} needs a title of 1 to {MAX_GUIDE_TITLE_CHARS} and a why of 1 to {MAX_GUIDE_WHY_CHARS} characters",
                st.path
            ));
        }
        if st.claims.len() > MAX_GUIDE_STOP_CLAIMS {
            return Err(format!(
                "review guide stop in {} names more than {MAX_GUIDE_STOP_CLAIMS} claims",
                st.path
            ));
        }
        for (i, id) in st.claims.iter().enumerate() {
            crate::config::check_id(id)?;
            if st.claims[..i].contains(id) {
                return Err(format!("review guide stop in {} names {id} twice", st.path));
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthorBundle {
    pub log_path: String,
    pub log_sha256: String,
}

/// Body for `kind = "proof"` (contract 8), written by `vibecheck-proof`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProofBody {
    pub after: StepRecord,
    /// Read from the log; readers re-read it.
    pub checker: Checker,
    /// The claim's functions, each with whether Verus proved it in this run.
    pub functions: Vec<FunctionResult>,
    /// The exact statement proved, and its hash.
    pub statement: String,
    pub statement_sha256: String,
    /// The hash the claim pins; `null` when nothing is pinned yet.
    pub statement_pinned: Option<String>,
    /// What the proof takes on trust.
    pub assumed: Vec<String>,
    /// Code in the proved crate that Verus does not check at all.
    pub unchecked: Vec<String>,
    pub inputs: Vec<Input>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checker {
    pub name: String,
    pub version: String,
    pub commit: String,
    pub strict: bool,
    pub success: bool,
    pub verified: u64,
    pub errors: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FunctionResult {
    pub name: String,
    pub proved: bool,
}

/// One input file the evidence depends on, as in `deps_sha256`'s lines.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub mode: String,
    pub blob: String,
    pub path: String,
}

/// A proof holds, as `proved`, only when Verus ran strictly, proved every
/// function the claim names, and the statement it proved is the one the
/// claim pins. Anything else is inconclusive, with the reasons in plain
/// words: a failed proof attempt does not show the property false. A body
/// that says more than its log is an error, never a verdict.
pub fn proof_verdict(
    b: &ProofBody,
    log: &str,
) -> Result<(Outcome, Option<Strength>, Vec<String>), String> {
    if sha256_hex(b.statement.as_bytes()) != b.statement_sha256 {
        return Err("the statement does not match its hash".into());
    }
    let mut why = Vec::new();
    if !step_ok(&b.after) {
        why.push(format!(
            "the proof checker failed: {}",
            failed_step(&b.after)
        ));
    }
    proof_against_log(b, log, &mut why)?;
    if b.functions.is_empty() {
        why.push("the claim names no functions".into());
    }
    match &b.statement_pinned {
        None => why.push(format!(
            "nobody has pinned what this proof must say yet (statement {})",
            short(&b.statement_sha256)
        )),
        Some(p) if *p != b.statement_sha256 => why.push(format!(
            "the code now proves a different statement ({}) than the claim pins ({}); a person must read it and re-pin",
            short(&b.statement_sha256),
            short(p)
        )),
        Some(_) => {}
    }
    Ok(if why.is_empty() {
        (Outcome::Holds, Some(Strength::Proved), why)
    } else {
        (Outcome::Inconclusive, None, why)
    })
}

fn short(hex: &str) -> &str {
    hex.get(..12).unwrap_or(hex)
}

fn failed_step(s: &StepRecord) -> String {
    if s.timed_out {
        "it ran out of time".into()
    } else if s.log_limit_exceeded {
        "its log grew past the limit".into()
    } else {
        match s.exit_code {
            Some(c) => format!("it exited with {c}"),
            None => "it was killed by a signal".into(),
        }
    }
}

/// Re-reads the checker's own output and fails if the body says more than it.
fn proof_against_log(b: &ProofBody, log: &str, why: &mut Vec<String>) -> Result<(), String> {
    let r = match crate::verus_log::read(log) {
        Ok(r) => r,
        Err(e) => {
            if b.checker.success || b.functions.iter().any(|f| f.proved) {
                return Err(format!(
                    "the record claims results its log does not hold: {e}"
                ));
            }
            why.push(format!("no usable Verus result: {e}"));
            return Ok(());
        }
    };
    let stated = Checker {
        name: "verus".into(),
        version: r.version.clone(),
        commit: r.commit.clone(),
        strict: r.strict,
        success: r.success,
        verified: r.verified,
        errors: r.errors,
    };
    if stated != b.checker {
        return Err("the checker summary does not match the log".into());
    }
    for f in &b.functions {
        if f.proved != r.proved(&f.name) {
            return Err(format!("the result for {} does not match the log", f.name));
        }
        if !f.proved {
            why.push(format!("Verus did not prove {}", f.name));
        }
    }
    if !r.strict {
        why.push(
            "Verus did not run in strict mode (--no-cheating), so the crate may assume things"
                .into(),
        );
    }
    if !r.clean() {
        why.push(format!(
            "Verus reported {} errors and {} verified items",
            r.errors, r.verified
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub log_path: String,
    pub key_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeBody {
    pub deployed_commit: String,
    pub environment: String,
    pub window_start: String,
    pub window_end: String,
    pub observations: u64,
    pub observed_as_worded: u64,
    pub violations: u64,
    pub min_observations: u64,
    pub probes: Vec<String>,
    pub samples: Vec<Value>,
    pub sources: Vec<Source>,
}

/// `probe` (contract 9): vibecheck's own servers sent requests to the
/// running app from outside, from a plan the team's agents never see.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeBody {
    /// The commit the app said it runs (self-reported by the app).
    pub deployed_commit: String,
    pub environment: String,
    /// Scheme, host and port only.
    pub target: String,
    pub plan_sha256: String,
    /// The claim version the private plan was written for.
    pub plan_claim_sha256: String,
    pub transcript: Transcript,
    pub exchanges: u64,
    pub checks: Vec<ProbeCheck>,
    pub could_not_run: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transcript {
    pub log_path: String,
    pub log_sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProbeCheck {
    pub name: String,
    pub passed: bool,
}

/// What a probe transcript says: exchanges made, each check's result in
/// order, and why it stopped early, if it did. Pure, so every reader gets
/// the same facts from the same bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProbeSummary {
    pub exchanges: u64,
    pub checks: Vec<ProbeCheck>,
    pub could_not_run: Option<String>,
}

pub fn probe_summary(log: &[u8]) -> Result<ProbeSummary, String> {
    let text = std::str::from_utf8(log).map_err(|_| "probe transcript is not UTF-8".to_string())?;
    let mut s = ProbeSummary {
        exchanges: 0,
        checks: Vec::new(),
        could_not_run: None,
    };
    for line in text.lines() {
        if line.starts_with(PROBE_EXCHANGE) {
            s.exchanges += 1;
        } else if let Some(rest) = line.strip_prefix(PROBE_CHECK) {
            let (passed, name) = match rest.split_once(' ') {
                Some(("passed", n)) => (true, n),
                Some(("failed", n)) => (false, n),
                _ => return Err(format!("probe transcript has a bad check line {line:?}")),
            };
            if s.checks.len() == MAX_PROBE_CHECKS || !text_ok(name) || name.is_empty() {
                return Err("probe transcript has too many or overlong checks".into());
            }
            s.checks.push(ProbeCheck {
                name: name.to_string(),
                passed,
            });
        } else if let Some(why) = line.strip_prefix(PROBE_COULD_NOT_RUN) {
            if s.could_not_run.is_some() || why.is_empty() || !text_ok(why) {
                return Err("probe transcript says more than once why it could not run".into());
            }
            s.could_not_run = Some(why.to_string());
        } else if !(line.is_empty() || line.starts_with(' ') || line.starts_with('#')) {
            return Err(format!("probe transcript has an unindented line {line:?}"));
        }
    }
    Ok(s)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Outcome {
    Holds,
    Broken,
    Inconclusive,
}

impl Outcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Holds => "holds",
            Outcome::Broken => "broken",
            Outcome::Inconclusive => "inconclusive",
        }
    }
}

/// A record as found: its file bytes, the logs it lists (by path relative
/// to it), and the `receipt.json` beside it, if any.
#[derive(Clone, Debug)]
pub struct RawRecord {
    /// Where it came from, for messages.
    pub origin: String,
    pub bytes: Vec<u8>,
    pub logs: BTreeMap<String, Vec<u8>>,
    pub receipt: Option<Vec<u8>>,
}

/// What a checked record says. Only these facts reach the claim graph.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Valid {
    pub origin: String,
    /// SHA-256 of the record's file bytes, what a ledger receipt names.
    pub record_sha256: String,
    pub kind: String,
    pub claim_id: String,
    pub claim_sha256: String,
    pub deps_sha256: String,
    pub commit: String,
    pub tree_hash: String,
    /// The base the record's old-code run used, if any (`subject.base_commit`).
    pub base_commit: Option<String>,
    pub outcome: Outcome,
    pub strength: Option<Strength>,
    pub trust: Trust,
    /// Why a receipt beside it did not raise its trust, if one did not.
    pub receipt_problem: Option<String>,
    /// For runtime records: where it was watched. Only production counts
    /// toward `observed`; a violation anywhere still breaks the claim.
    pub environment: Option<String>,
    /// For `test` records: the command run on the new code, and `fails_with`.
    pub test_command: Option<String>,
    pub test_fails_with: Option<String>,
    /// For `comparison` records: each difference's category, self-reported
    /// by the comparing tool. The claim graph checks them against the
    /// claim's `[claim.compare] declared`.
    pub categories: Vec<String>,
    /// For `runtime` records: observations made under the current wording,
    /// and the probes that reported.
    pub observed_as_worded: u64,
    pub probes: Vec<String>,
    /// For `review` records: the paths the reviewer broke on purpose.
    pub mutant_paths: Vec<String>,
    /// For `review` records: the paths of mutants the claim's tests killed.
    pub killed_paths: Vec<String>,
    pub not_proven: Vec<String>,
    /// The session that made it, when its block checks out under a pinned
    /// ledger key. `None` says nothing about who made it.
    pub session: Option<crate::session::Verified>,
}

/// Checks a record. `ledger_keys` are the ledger keys the owner pinned.
pub fn check(raw: &RawRecord, ledger_keys: &[TrustedKey]) -> Result<Valid, String> {
    let (value, record) = parse_strict(&raw.bytes)?;
    check_fields(&record)?;
    check_logs(&record, &raw.logs)?;
    check_producer(&value, &record)?;
    let probe_signer = probe_independent(&record, ledger_keys)?;
    let (outcome, strength, environment) = recompute(&record, &raw.logs)?;
    let stated = record.strength.as_deref();
    // A label counts only on a holding record, so it must be exactly right
    // there. Elsewhere it is ignored: the runtime part labels its broken
    // records `observed`, and refusing those would hide a violation.
    let label_ok = match outcome {
        Outcome::Holds => stated == strength.map(Strength::as_str),
        _ => stated.is_none_or(|s| parse_strength(s).is_ok()),
    };
    if record.outcome != outcome.as_str() || !label_ok {
        return Err(format!(
            "says {} / {} but its body gives {} / {}",
            record.outcome,
            stated.unwrap_or("none"),
            outcome.as_str(),
            strength.map_or("none", Strength::as_str)
        ));
    }
    let (mut trust, receipt_problem) = receipt_trust(raw, ledger_keys);
    if probe_signer {
        // A pinned ledger signed it as producer: the authoring agent never
        // held that key, which is what a countersignature gives.
        trust = trust.max(Trust::Countersigned);
    }
    check_not_proven(&record, trust)?;
    let (session, outcome, strength) =
        reviewed_by_another(raw, &value, &record, ledger_keys, (outcome, strength))?;
    Ok(Valid {
        origin: raw.origin.clone(),
        record_sha256: sha256_hex(&raw.bytes),
        kind: record.kind.clone(),
        claim_id: record.claim.id.clone(),
        claim_sha256: record.claim.claim_sha256.clone(),
        deps_sha256: record.subject.deps_sha256.clone(),
        commit: record.subject.commit.clone(),
        tree_hash: record.subject.tree_hash.clone(),
        base_commit: record.subject.base_commit.clone(),
        outcome,
        strength,
        trust,
        receipt_problem,
        environment,
        test_command: (record.kind == "test")
            .then(|| record.body["after"]["command"].as_str().map(str::to_string))
            .flatten(),
        test_fails_with: (record.kind == "test")
            .then(|| record.body["fails_with"].as_str().map(str::to_string))
            .flatten(),
        categories: strings(&record.body["differences"], "category"),
        observed_as_worded: record.body["observed_as_worded"].as_u64().unwrap_or(0),
        probes: record.body["probes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|p| p.as_str().map(str::to_string))
            .collect(),
        mutant_paths: strings(&record.body["mutants"], "path"),
        // Only labels the checker recomputed: a review without its clean
        // run has its killed labels ignored.
        killed_paths: record.body["mutants"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|m| m["result"] == "killed" && !record.body["clean"].is_null())
            .filter_map(|m| m["path"].as_str().map(str::to_string))
            .collect(),
        not_proven: record.not_proven.clone(),
        session,
    })
}

/// "Reviewed" means a different session, and only verified sessions say so:
/// the reviewer's from the record, the author's from the run bundle it
/// carries. Names a reviewer writes itself never do. The record stays valid;
/// for this reader it does not hold.
/// Also checks the record's own session block, which every record must
/// pass, and returns that session.
fn reviewed_by_another(
    raw: &RawRecord,
    value: &Value,
    r: &Record,
    pinned: &[TrustedKey],
    (outcome, strength): (Outcome, Option<Strength>),
) -> Result<SessionAndOutcome, String> {
    let reviewer = check_session(raw, value, r, pinned)?;
    if strength != Some(Strength::Reviewed) {
        return Ok((reviewer, outcome, strength));
    }
    let author = author_session(r, &raw.logs, pinned)?;
    Ok(
        if crate::session::same_session(author.as_ref(), reviewer.as_ref()) {
            (reviewer, Outcome::Inconclusive, None)
        } else {
            (reviewer, outcome, strength)
        },
    )
}

type SessionAndOutcome = (Option<crate::session::Verified>, Outcome, Option<Strength>);

/// The author's session, from the run bundle a review carries, when that
/// bundle is authentic, covers the reviewed code (same tree and base), and its session block
/// checks out under a pinned ledger key. A bundle that is listed but does
/// not check out makes the record invalid.
fn author_session(
    r: &Record,
    logs: &BTreeMap<String, Vec<u8>>,
    pinned: &[TrustedKey],
) -> Result<Option<crate::session::Verified>, String> {
    let Some(b) = r.body.get("author_bundle").filter(|b| !b.is_null()) else {
        return Ok(None);
    };
    let b: AuthorBundle =
        serde_json::from_value(b.clone()).map_err(|e| format!("review author_bundle: {e}"))?;
    let bytes = step_log(r, &b.log_path, &b.log_sha256, logs)?;
    let bundle = crate::validate::check_authentic(bytes, &crate::keys::Trust::default())
        .map_err(|e| format!("review author_bundle: {e}"))?;
    // A review runs after verify committed its proof, so its record names
    // that proof commit; the author's bundle names the code commit before
    // it. Both name the same code tree, which verify computes without the
    // proof files, so the match is on the tree (and the base, when given).
    let same_base = r
        .subject
        .base_commit
        .as_ref()
        .is_none_or(|b| *b == bundle.subject.base_commit);
    if bundle.subject.tree_hash != r.subject.tree_hash || !same_base {
        return Err("review author_bundle is not the run for the reviewed code".into());
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    Ok(crate::session::verified(
        &value,
        &bundle.signature.key_id,
        pinned,
    ))
}

/// A session block must check out, or the record is refused. Its
/// `not_proven` must say that different sessions are not different people,
/// and that it was made while its session was valid unless a pinned
/// ledger received it inside the session's window. A review must name its
/// own session as the reviewer's.
fn check_session(
    raw: &RawRecord,
    value: &Value,
    r: &Record,
    pinned: &[TrustedKey],
) -> Result<Option<crate::session::Verified>, String> {
    let Some(block) = crate::session::check_block(value, &r.signature.key_id)? else {
        return Ok(None);
    };
    let verified = crate::session::verified(value, &r.signature.key_id, pinned);
    let received = raw
        .receipt
        .as_ref()
        .and_then(|b| receipt::check(b, &raw.bytes, pinned).ok())
        .map(|rc| rc.received_at);
    let in_window = matches!((&received, &verified),
        (Some(at), Some(v)) if crate::session::received_in_window(at, v));
    let mut needed = vec![crate::session::NOT_PROVEN_PEOPLE];
    if !in_window {
        needed.push(crate::session::NOT_PROVEN_WINDOW);
    }
    if let Some(line) = needed
        .iter()
        .find(|l| !r.not_proven.iter().any(|n| n == *l))
    {
        return Err(format!("not_proven leaves out {line:?}"));
    }
    if r.kind == "review" {
        let named = r.body["reviewer_session"].as_str();
        if named.is_some_and(|n| n != block.statement.session_id) {
            return Err("review reviewer_session is not the session that signed it".into());
        }
    }
    Ok(verified)
}

/// A `probe` record counts only when a ledger key the reader pinned signed
/// it, and only for the claim version its private plan was written for.
/// Anything else is refused, so it reads "can't tell", never holds. True
/// for a probe record that passes.
fn probe_independent(r: &Record, ledger_keys: &[TrustedKey]) -> Result<bool, String> {
    if r.kind != "probe" {
        return Ok(false);
    }
    if !ledger_keys.iter().any(|k| k.key_id == r.signature.key_id) {
        return Err(
            "a probe record counts only when a ledger key you pinned signed it, and this one did not"
                .into(),
        );
    }
    if r.body["plan_claim_sha256"].as_str() != Some(r.claim.claim_sha256.as_str()) {
        return Err(
            "the probe plan was written for a different version of the claim than the record names"
                .into(),
        );
    }
    Ok(true)
}

/// `field` of every object in the list `v`, which the kind's typed body
/// already checked.
fn strings(v: &Value, field: &str) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|o| o[field].as_str().map(str::to_string))
        .collect()
}

/// What `check_signed` found: a record in canonical form, with known fields
/// and a producer signature that matches, whose logs are not checked yet.
/// Its stated outcome is NOT recomputed, so it must never be shown as
/// holding: only `check` recomputes an outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signed {
    pub kind: String,
    pub claim_id: String,
    pub subject: Subject,
    pub producer_key_id: String,
    pub logs: Vec<LogRef>,
}

/// Checks a record whose logs have not arrived (the ledger accepts it as
/// "signed, logs not checked yet"): canonical form, fields, the listed log
/// paths, the producer signature, the not-proven lines a self-signed
/// record must carry, and its session block if it has one. The same steps `check` runs before it reads logs.
pub fn check_signed(bytes: &[u8]) -> Result<Signed, String> {
    let (value, record) = parse_strict(bytes)?;
    check_fields(&record)?;
    check_log_refs(&record)?;
    check_producer(&value, &record)?;
    check_not_proven(&record, Trust::SelfSigned)?;
    // The session block, as `check` checks it with no receipt and no pinned
    // ledger: a bad block is refused here too.
    let unreceived = RawRecord {
        origin: String::new(),
        bytes: bytes.to_vec(),
        logs: BTreeMap::new(),
        receipt: None,
    };
    check_session(&unreceived, &value, &record, &[])?;
    Ok(Signed {
        kind: record.kind.clone(),
        claim_id: record.claim.id.clone(),
        subject: record.subject.clone(),
        producer_key_id: record.signature.key_id.clone(),
        logs: record.logs.clone(),
    })
}

/// The trust a receipt gives, from the core's receipt checker. A receipt
/// that is missing, malformed, for other bytes, or from an unpinned key
/// leaves the record self-signed.
pub fn receipt_trust(raw: &RawRecord, pinned: &[TrustedKey]) -> (Trust, Option<String>) {
    let Some(bytes) = &raw.receipt else {
        return (Trust::SelfSigned, None);
    };
    match receipt::check(bytes, &raw.bytes, pinned) {
        Err(e) => (Trust::SelfSigned, Some(e)),
        Ok(r) => {
            let has = |w: &str| r.ledger_checked.iter().any(|c| c == w);
            let disagreed = r
                .rerun
                .as_ref()
                .is_some_and(|(outcome, _)| outcome == "disagrees");
            if disagreed {
                // The team server ran it itself and got another result: never
                // a countersignature, whatever level the reader asks for.
                let why = "the team server re-ran it and got another result";
                (Trust::SelfSigned, Some(why.into()))
            } else if !(has("producer_signature") && has("outcome_recomputed")) {
                let why = "the receipt does not say the ledger checked the signature and outcome";
                (Trust::SelfSigned, Some(why.into()))
            } else if r.re_ran() {
                (Trust::ReRun, None)
            } else {
                (Trust::Countersigned, None)
            }
        }
    }
}

fn parse_strict(bytes: &[u8]) -> Result<(Value, Record), String> {
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(format!("larger than {MAX_RECORD_BYTES} bytes"));
    }
    let value: Value = serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))?;
    let record: Record = serde_json::from_value(value.clone())
        .map_err(|e| format!("does not match {SCHEMA}: {e}"))?;
    let again = serde_json::to_value(&record).map_err(|e| e.to_string())?;
    if again != value {
        return Err("has fields that do not round-trip".into());
    }
    let mut canonical = canonical_bytes(&value)?;
    canonical.push(b'\n');
    if canonical != bytes {
        return Err("is not in canonical form".into());
    }
    Ok((value, record))
}

fn text_ok(s: &str) -> bool {
    s.len() <= MAX_TEXT_BYTES
}

fn time_ok(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 20
        && b.len() <= 40
        && s.ends_with('Z')
        && b[4] == b'-'
        && b[7] == b'-'
        && b[10] == b'T'
        && b[..4].iter().all(u8::is_ascii_digit)
}

fn check_fields(r: &Record) -> Result<(), String> {
    if r.schema != SCHEMA {
        return Err(format!("schema is {:?}, expected {SCHEMA:?}", r.schema));
    }
    crate::config::check_id(&r.claim.id)?;
    let s = &r.subject;
    if !is_lower_hex(&r.claim.claim_sha256, 64) || !is_lower_hex(&s.deps_sha256, 64) {
        return Err("claim_sha256 or deps_sha256 is not a SHA-256 hex digest".into());
    }
    if !is_git_oid(&s.commit)
        || !is_git_oid(&s.tree_hash)
        || s.base_commit.as_deref().is_some_and(|b| !is_git_oid(b))
    {
        return Err("subject has a git id that is not one".into());
    }
    if !time_ok(&r.produced_at) {
        return Err("produced_at is not an RFC 3339 UTC time".into());
    }
    let texts = [
        &r.claim.says,
        &s.repo,
        &r.produced_by.role,
        &r.produced_by.tool,
    ];
    let session_ok = r.produced_by.session.as_deref().is_none_or(text_ok);
    if !texts.iter().all(|t| text_ok(t)) || !session_ok {
        return Err(format!(
            "a text field is longer than {MAX_TEXT_BYTES} bytes"
        ));
    }
    if r.not_proven.is_empty() || r.not_proven.len() > MAX_NOT_PROVEN {
        return Err(format!("not_proven must list 1 to {MAX_NOT_PROVEN} lines"));
    }
    Ok(())
}

/// Log paths stay inside the record's directory, and every one hashes to
/// what the record says.
fn check_logs(r: &Record, logs: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    check_log_refs(r)?;
    for log in &r.logs {
        let bytes = logs
            .get(&log.path)
            .ok_or_else(|| format!("log {} is missing", log.path))?;
        if sha256_hex(bytes) != log.sha256 {
            return Err(format!(
                "log {} does not hash to what the record says",
                log.path
            ));
        }
    }
    Ok(())
}

/// The listed logs: few enough, each at an allowed path listed once, each
/// named by a SHA-256 digest.
fn check_log_refs(r: &Record) -> Result<(), String> {
    if r.logs.len() > MAX_LOGS_PER_RECORD {
        return Err(format!("lists more than {MAX_LOGS_PER_RECORD} logs"));
    }
    for (i, log) in r.logs.iter().enumerate() {
        if !safe_relative(&log.path) || r.logs[..i].iter().any(|o| o.path == log.path) {
            return Err(format!("log path {:?} is not allowed", log.path));
        }
        if !is_lower_hex(&log.sha256, 64) {
            return Err(format!("log {} is not named by a SHA-256 digest", log.path));
        }
    }
    Ok(())
}

/// A path inside a record's directory that is neither the record nor its receipt.
pub fn safe_relative(path: &str) -> bool {
    !path.is_empty()
        && !path.starts_with('/')
        && path != RECORD_FILE
        && path != receipt::RECEIPT_FILE
        && path
            .split('/')
            .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

fn check_producer(value: &Value, r: &Record) -> Result<(), String> {
    let s = &r.signature;
    if s.alg != "ed25519" {
        return Err(format!("signature alg {:?} is not ed25519", s.alg));
    }
    let key = decode_public_key(&s.public_key)?;
    if encode_public_key(&key.key).trim_end() != s.public_key || key.key_id != s.key_id {
        return Err("signature key_id or public_key is not canonical".into());
    }
    verify(&key.key, &signing_bytes(value)?, &s.sig)
        .map_err(|_| "producer signature does not match".to_string())
}

fn check_not_proven(r: &Record, trust: Trust) -> Result<(), String> {
    let mut needed = vec![NP_MEANING];
    if trust != Trust::ReRun {
        needed.push(NP_FORGED);
    }
    match r.kind.as_str() {
        "test" | "simulation" => needed.push(NP_HERMETIC),
        "proof" => needed.extend([NP_HERMETIC, NP_PROOF, NP_PINNED, NP_CHECKER]),
        "review" => needed.push(NP_MUTANTS),
        "runtime" => needed.push(NP_WINDOW),
        "comparison" => needed.push(NP_CALLED),
        "probe" => {
            needed.extend([NP_DEPLOYED, NP_UNTRIED, NP_RECOGNIZED]);
            if r.body["environment"].as_str() != Some(PRODUCTION) {
                needed.push(NP_NOT_PRODUCTION);
            }
        }
        _ => {}
    }
    // A proof's trusted assumptions and unchecked code are named, not hidden.
    if r.kind == "proof" {
        for key in ["assumed", "unchecked"] {
            if let Some(lines) = r.body[key].as_array() {
                needed.extend(lines.iter().filter_map(Value::as_str));
            }
        }
    }
    for line in needed {
        if !r.not_proven.iter().any(|l| l == line) {
            return Err(format!("not_proven leaves out {line:?}"));
        }
    }
    if r.not_proven.iter().any(|l| l.is_empty() || !text_ok(l)) {
        return Err("not_proven has an empty or overlong line".into());
    }
    Ok(())
}

fn typed<T: serde::de::DeserializeOwned + Serialize>(
    body: &Value,
    kind: &str,
) -> Result<T, String> {
    let t: T = serde_json::from_value(body.clone())
        .map_err(|e| format!("{kind} body does not match: {e}"))?;
    if serde_json::to_value(&t).map_err(|e| e.to_string())? != *body {
        return Err(format!("{kind} body has fields that do not round-trip"));
    }
    Ok(t)
}

pub fn step_ok(s: &StepRecord) -> bool {
    s.exit_code == Some(0) && s.signal.is_none() && !s.timed_out && !s.log_limit_exceeded
}

pub fn step_failed_by_itself(s: &StepRecord) -> bool {
    s.exit_code.is_some_and(|c| c != 0)
        && s.signal.is_none()
        && !s.timed_out
        && !s.log_limit_exceeded
}

/// A step's log must be one of the record's logs, with the same hash.
fn step_log<'a>(
    r: &Record,
    log_path: &str,
    log_sha256: &str,
    logs: &'a BTreeMap<String, Vec<u8>>,
) -> Result<&'a [u8], String> {
    let listed = r
        .logs
        .iter()
        .any(|l| l.path == log_path && l.sha256 == log_sha256);
    match logs.get(log_path) {
        Some(bytes) if listed => Ok(bytes),
        _ => Err(format!("{log_path} is not a log the record lists")),
    }
}

/// `matched_line` contains `fails_with` and is a whole line of `log`.
pub fn shown_line(fails_with: &str, matched: &str, log: &[u8]) -> bool {
    !fails_with.is_empty()
        && matched.contains(fails_with)
        && log.split(|c| *c == b'\n').any(|line| {
            line == matched.as_bytes() || line.strip_suffix(b"\r") == Some(matched.as_bytes())
        })
}

type Recomputed = (Outcome, Option<Strength>, Option<String>);

fn recompute(r: &Record, logs: &BTreeMap<String, Vec<u8>>) -> Result<Recomputed, String> {
    let k = r.kind.as_str();
    let (outcome, strength) = match k {
        "test" => test_outcome(r, &typed(&r.body, k)?, logs)?,
        "simulation" => simulation_outcome(r, &typed(&r.body, k)?, logs)?,
        "comparison" => comparison_outcome(&typed(&r.body, k)?)?,
        "review" => review_outcome(r, &typed(&r.body, k)?, logs)?,
        "proof" => {
            let b: ProofBody = typed(&r.body, k)?;
            let log = step_log(r, &b.after.log_path, &b.after.log_sha256, logs)?;
            let (o, s, _) = proof_verdict(&b, &String::from_utf8_lossy(log))?;
            (o, s)
        }
        "runtime" => {
            let b: RuntimeBody = typed(&r.body, k)?;
            let o = runtime_outcome(r, &b, logs)?;
            return Ok((o.0, o.1, Some(b.environment)));
        }
        "probe" => {
            let b: ProbeBody = typed(&r.body, k)?;
            let o = probe_outcome(r, &b, logs)?;
            return Ok((o.0, o.1, Some(b.environment)));
        }
        other => return Err(format!("unknown kind {other:?}")),
    };
    Ok((outcome, strength, None))
}

fn step_outcome(s: &StepRecord, label: Strength) -> (Outcome, Option<Strength>) {
    if step_ok(s) {
        (Outcome::Holds, Some(label))
    } else if step_failed_by_itself(s) {
        (Outcome::Broken, None)
    } else {
        (Outcome::Inconclusive, None)
    }
}

fn test_outcome(
    r: &Record,
    b: &TestBody,
    logs: &BTreeMap<String, Vec<u8>>,
) -> Result<(Outcome, Option<Strength>), String> {
    step_log(r, &b.after.log_path, &b.after.log_sha256, logs)?;
    let (outcome, strength) = step_outcome(&b.after, Strength::Checked);
    let Some(before) = &b.before else {
        return Ok((outcome, strength));
    };
    let before_log = step_log(r, &before.log_path, &before.log_sha256, logs)?;
    if outcome != Outcome::Holds {
        return Ok((outcome, strength));
    }
    let shown = match (&b.fails_with, &b.matched_line) {
        (Some(f), Some(m)) => step_failed_by_itself(before) && shown_line(f, m, before_log),
        _ => false,
    };
    let label = if shown {
        Strength::Shown
    } else {
        Strength::Checked
    };
    Ok((Outcome::Holds, Some(label)))
}

/// Recomputed with the simulation crate's own `summarize`, so the gate and
/// the simulation part read a driver log the same way.
fn simulation_outcome(
    r: &Record,
    b: &SimulationBody,
    logs: &BTreeMap<String, Vec<u8>>,
) -> Result<(Outcome, Option<Strength>), String> {
    let log = step_log(r, &b.after.log_path, &b.after.log_sha256, logs)?;
    let text = std::str::from_utf8(log).map_err(|_| "simulation log is not UTF-8".to_string())?;
    let last = text
        .lines()
        .rev()
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    if last != format!("{}{}", vibecheck_sim::judge::INPUTS_PREFIX, b.inputs) {
        return Err("simulation inputs do not match the log's last line".into());
    }
    let (inputs, summary) = vibecheck_sim::judge::summarize(text)?;
    let report = serde_json::to_value(&summary).map_err(|e| e.to_string())?;
    if inputs != b.inputs || report != b.report {
        return Err("simulation inputs or report differ from what the log gives".into());
    }
    let (outcome, strength) = step_outcome(&b.after, Strength::ShownBroadly);
    let enough = inputs >= 100 && !summary.properties.is_empty() && summary.determinism.matched;
    if outcome == Outcome::Holds && !enough {
        return Ok((Outcome::Inconclusive, None));
    }
    Ok((outcome, strength))
}

/// Holds when every difference is marked declared. The marks are the
/// producer's; the claim graph also checks each category against the
/// claim's own `declared` list, so a false mark can only make it broken.
fn comparison_outcome(b: &ComparisonBody) -> Result<(Outcome, Option<Strength>), String> {
    if b.differences.len() > MAX_DIFFERENCES || b.differences.len() as u64 > b.inputs {
        return Err("comparison lists more differences than inputs".into());
    }
    if b.differences
        .iter()
        .any(|d| !is_lower_hex(&d.input_sha256, 64))
    {
        return Err("comparison difference input_sha256 is not a digest".into());
    }
    Ok(if b.differences.iter().any(|d| !d.declared) {
        (Outcome::Broken, None)
    } else if b.inputs >= 100 {
        (Outcome::Holds, Some(Strength::ShownBroadly))
    } else {
        (Outcome::Inconclusive, None)
    })
}

fn review_outcome(
    r: &Record,
    b: &ReviewBody,
    logs: &BTreeMap<String, Vec<u8>>,
) -> Result<(Outcome, Option<Strength>), String> {
    if b.mutants.len() > MAX_MUTANTS {
        return Err(format!("review lists more than {MAX_MUTANTS} mutants"));
    }
    let clean = match &b.clean {
        Some(c) => Some((c, step_log(r, &c.log_path, &c.log_sha256, logs)?)),
        None => None,
    };
    let mut exit_only = false;
    for m in &b.mutants {
        let killed = m.result == MutantResult::Killed;
        let bad_line = m.line.is_some_and(|l| l == 0 || l > MAX_MUTANT_LINE);
        if !is_lower_hex(&m.patch_sha256, 64) || killed != m.killed_by.is_some() || bad_line {
            return Err("review mutant is malformed".into());
        }
        let log = step_log(r, &m.log_path, &m.log_sha256, logs)?;
        match (&clean, &m.ended) {
            (None, None) => {}
            (Some((c, clean_log)), Some(e)) => {
                let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
                let (log, clean_log) = (text(log), text(clean_log));
                let run = Ended {
                    exit_code: e.exit_code,
                    timed_out: e.timed_out,
                    log: &log,
                };
                let base = Ended {
                    exit_code: c.exit_code,
                    timed_out: c.timed_out,
                    log: &clean_log,
                };
                if verdict(run, e.changed_tracked, base) != m.result {
                    return Err(format!(
                        "review says a break at {} was {:?}, but its logs do not give that",
                        m.path, m.result
                    ));
                }
                exit_only |= killed && !names_a_failure(&log);
            }
            _ => {
                return Err(
                    "a review states how each break's run ended only with its clean run".into(),
                )
            }
        }
    }
    if exit_only && !r.not_proven.iter().any(|l| l == NP_EXIT_ONLY) {
        return Err(format!("not_proven leaves out {NP_EXIT_ONLY:?}"));
    }
    // The guide is checked for shape only; nothing below reads it.
    if let Some(g) = &b.guide {
        check_guide(g)?;
        if !r.not_proven.iter().any(|l| l == NP_GUIDE) {
            return Err(format!("not_proven leaves out {NP_GUIDE:?}"));
        }
    }
    // Recomputed, not trusted: different only when both sessions are given and differ.
    let differ = matches!((&b.author_session, &b.reviewer_session), (Some(a), Some(v)) if a != v);
    if b.same_session == differ {
        return Err("review same_session does not follow from the two sessions".into());
    }
    let survived = b.mutants.iter().any(|m| m.result == MutantResult::Survived);
    // Without its clean run, nothing re-derives a `killed` label.
    let killed = b.clean.is_some() && b.mutants.iter().any(|m| m.result == MutantResult::Killed);
    Ok(if survived {
        (Outcome::Broken, None)
    } else if killed && !b.same_session {
        (Outcome::Holds, Some(Strength::Reviewed))
    } else {
        (Outcome::Inconclusive, None)
    })
}

fn runtime_outcome(
    r: &Record,
    b: &RuntimeBody,
    logs: &BTreeMap<String, Vec<u8>>,
) -> Result<(Outcome, Option<Strength>), String> {
    if b.deployed_commit != r.subject.commit {
        return Err("runtime deployed_commit is not the record's commit".into());
    }
    let shape = b.samples.len() <= MAX_SAMPLES
        && time_ok(&b.window_start)
        && time_ok(&b.window_end)
        && b.observed_as_worded <= b.observations
        && b.violations <= b.observations
        && text_ok(&b.environment);
    if !shape {
        return Err("runtime body is malformed".into());
    }
    for s in &b.sources {
        if !r.logs.iter().any(|l| l.path == s.log_path) || !logs.contains_key(&s.log_path) {
            return Err(format!(
                "runtime source {} is not a log the record lists",
                s.log_path
            ));
        }
    }
    Ok(if b.violations > 0 {
        (Outcome::Broken, None)
    } else if b.min_observations >= 1 && b.observed_as_worded >= b.min_observations {
        (Outcome::Holds, Some(Strength::Observed))
    } else {
        (Outcome::Inconclusive, None)
    })
}

/// Any failed check breaks the claim. It holds only when the probe ran to
/// the end, made at least one exchange and checked something, and every
/// check passed. The checks are recomputed from the transcript.
fn probe_outcome(
    r: &Record,
    b: &ProbeBody,
    logs: &BTreeMap<String, Vec<u8>>,
) -> Result<(Outcome, Option<Strength>), String> {
    if b.deployed_commit != r.subject.commit {
        return Err("probe deployed_commit is not the record's commit".into());
    }
    let shape = is_lower_hex(&b.plan_sha256, 64)
        && is_lower_hex(&b.plan_claim_sha256, 64)
        && text_ok(&b.environment)
        && !b.environment.is_empty()
        && text_ok(&b.target)
        && b.could_not_run.as_deref().is_none_or(text_ok);
    if !shape {
        return Err("probe body is malformed".into());
    }
    let log = step_log(r, &b.transcript.log_path, &b.transcript.log_sha256, logs)?;
    let s = probe_summary(log)?;
    if s.exchanges != b.exchanges || s.checks != b.checks || s.could_not_run != b.could_not_run {
        return Err(
            "probe exchanges, checks or could_not_run differ from what the transcript gives".into(),
        );
    }
    Ok(if s.checks.iter().any(|c| !c.passed) {
        (Outcome::Broken, None)
    } else if s.could_not_run.is_none() && s.exchanges >= 1 && !s.checks.is_empty() {
        (Outcome::Holds, Some(Strength::Probed))
    } else {
        (Outcome::Inconclusive, None)
    })
}

/// Whether a retired record (one `vibecheck evidence retire` moved under
/// `RETIRED_DIR`, in a directory named `dir_name`) still counts. Only one
/// that checks out, is named after its own hash, and says broken does, and
/// it counts as broken; a retired record that says anything else no longer
/// counts. An error when its directory isn't named after its hash, like a
/// record that doesn't check out.
pub fn retired_counts(v: &Valid, dir_name: &str) -> Result<bool, String> {
    if v.record_sha256 != dir_name {
        return Err("its directory is not named after its hash".into());
    }
    Ok(v.outcome == Outcome::Broken)
}

/// The outcome and strength `record`'s body gives, by the rules `check`
/// applies, for a producer filling them in before it signs.
pub fn derive(
    record: &Record,
    logs: &BTreeMap<String, Vec<u8>>,
) -> Result<(Outcome, Option<Strength>), String> {
    let (outcome, strength, _) = recompute(record, logs)?;
    Ok((outcome, strength))
}
