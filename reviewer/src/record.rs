//! The `review` evidence record (contract 2, `vibecheck/evidence/v1`) and the
//! rule that turns its mutants into an outcome and strength. Readers must
//! recompute that rule from the body and reject a record that disagrees, so it
//! lives here as one small function with no other inputs.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::classify::RunVerdict;
pub use vibecheck_core::evidence::{CleanRun, Guide, GuideStop, MutantEnded};

pub const EVIDENCE_SCHEMA: &str = "vibecheck/evidence/v1";
pub const RECORD_FILE: &str = "record.json";

/// Whether records state how each run ended and the clean run, so readers
/// recompute every break's result. Off until the ledger and the web app
/// accept those fields; until then no `killed` label counts toward holding.
pub const STATES_RUNS: bool = true;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MutantResult {
    pub path: String,
    /// The broken line: 1-based, in the head version of `path`. Absent in
    /// records written before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Plain words: where, what was changed, and to what.
    pub description: String,
    /// SHA-256 of the patch file in `patches/`, which reapplies the break.
    pub patch_sha256: String,
    pub result: RunVerdict,
    /// The test command that noticed it; `null` unless `killed`.
    pub killed_by: Option<String>,
    pub log_path: String,
    pub log_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<MutantEnded>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewBody {
    pub mutants: Vec<MutantResult>,
    /// Self-reported, read from the attestation bundle for this commit.
    pub author_session: Option<String>,
    /// Self-reported by whoever ran `vibecheck review`.
    pub reviewer_session: Option<String>,
    /// True unless both sessions are known and differ: the reviewer cannot
    /// show it is someone else when either side did not say who it was.
    pub same_session: bool,
    pub reviewer_notes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean: Option<CleanRun>,
    /// The author's attestation for this tree and base, copied into the
    /// record's logs, so a reader can check both sessions instead of taking
    /// `author_session` on its word. Only a bundle that is authentic and
    /// matches the record is attached: any other makes the record invalid.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author_bundle: Option<LogRef>,
    /// The reviewing agent's guided reading of the change (`--guide`):
    /// signed in, never counted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guide: Option<Guide>,
}

/// A file among the record's `logs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogRef {
    pub log_path: String,
    pub log_sha256: String,
}

/// Where the author's bundle goes in a record's directory.
pub const AUTHOR_BUNDLE_LOG: &str = "logs/author-bundle.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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

/// Contract 2's review rule: any survivor breaks the claim; `reviewed` needs
/// at least one killed mutant, a different session, and the clean run stated
/// so readers can recompute the kill; anything else shows nothing either way.
/// `unclear` and `did_not_build` never count as killed.
pub fn outcome(body: &ReviewBody) -> (Outcome, Option<&'static str>) {
    let survived = body
        .mutants
        .iter()
        .any(|m| m.result == RunVerdict::Survived);
    let killed =
        body.clean.is_some() && body.mutants.iter().any(|m| m.result == RunVerdict::Killed);
    if survived {
        (Outcome::Broken, None)
    } else if killed && !body.same_session {
        (Outcome::Holds, Some("reviewed"))
    } else {
        (Outcome::Inconclusive, None)
    }
}

/// The fixed minimum `not_proven` lines for a review record, plus any the
/// run adds.
pub fn not_proven(body: &ReviewBody, extra: &[String]) -> Vec<String> {
    let mut out = vec![
        "that the sentence and the evidence mean the same thing".to_string(),
        "that the record was not forged by something holding the producer's key".to_string(),
        "that the mutants tried are the ones that matter".to_string(),
    ];
    let unjudged = body
        .mutants
        .iter()
        .filter(|m| matches!(m.result, RunVerdict::Unclear | RunVerdict::DidNotBuild))
        .count();
    if unjudged > 0 {
        out.push(format!("{unjudged} deliberate breaks could not be judged"));
    }
    if body.same_session {
        out.push(
            "that the reviewer is not the author: the sessions are the same, or one was not given"
                .to_string(),
        );
    }
    if body.guide.is_some() {
        out.push(vibecheck_core::evidence::NP_GUIDE.to_string());
    }
    out.extend(extra.iter().cloned());
    out
}

/// The record without its signature, ready to sign.
#[allow(clippy::too_many_arguments)]
pub fn unsigned_record(
    claim: Value,
    subject: Value,
    produced_by: Value,
    produced_at: &str,
    body: &ReviewBody,
    logs: Vec<(String, String)>,
    extra_not_proven: &[String],
) -> Result<Value, String> {
    let (outcome, strength) = outcome(body);
    let logs: Vec<Value> = logs
        .into_iter()
        .map(|(path, sha256)| serde_json::json!({ "path": path, "sha256": sha256 }))
        .collect();
    Ok(serde_json::json!({
        "schema": EVIDENCE_SCHEMA,
        "kind": "review",
        "claim": claim,
        "subject": subject,
        "outcome": outcome.as_str(),
        "strength": strength,
        "produced_by": produced_by,
        "produced_at": produced_at,
        "body": serde_json::to_value(body).map_err(|e| e.to_string())?,
        "logs": logs,
        "not_proven": not_proven(body, extra_not_proven),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(results: &[RunVerdict], same: bool) -> ReviewBody {
        ReviewBody {
            mutants: results
                .iter()
                .map(|&result| MutantResult {
                    path: "a.rs".into(),
                    line: Some(1),
                    description: String::new(),
                    patch_sha256: String::new(),
                    result,
                    killed_by: None,
                    log_path: String::new(),
                    log_sha256: String::new(),
                    ended: None,
                })
                .collect(),
            author_session: None,
            reviewer_session: None,
            same_session: same,
            reviewer_notes: Vec::new(),
            clean: None,
            author_bundle: None,
            guide: None,
        }
    }

    #[test]
    fn one_survivor_outweighs_any_number_of_kills() {
        use RunVerdict::*;
        let b = body(&[Killed, Killed, Killed, Survived], false);
        assert_eq!(outcome(&b), (Outcome::Broken, None));
    }

    #[test]
    fn unjudged_breaks_and_self_review_never_earn_reviewed() {
        use RunVerdict::*;
        assert_eq!(
            outcome(&body(&[Unclear, DidNotBuild], false)).0,
            Outcome::Inconclusive
        );
        assert_eq!(outcome(&body(&[], false)).0, Outcome::Inconclusive);
        assert_eq!(outcome(&body(&[Killed], true)).0, Outcome::Inconclusive);
        // A kill counts only when readers can recompute it from the clean run.
        let mut b = body(&[Killed, Unclear], false);
        assert_eq!(outcome(&b).0, Outcome::Inconclusive);
        b.clean = Some(CleanRun {
            exit_code: Some(0),
            timed_out: false,
            log_path: "logs/clean.log".into(),
            log_sha256: String::new(),
        });
        assert_eq!(outcome(&b), (Outcome::Holds, Some("reviewed")));
        let lines = not_proven(&body(&[Killed, Unclear, DidNotBuild], true), &[]);
        assert!(lines.contains(&"2 deliberate breaks could not be judged".to_string()));
        assert!(lines
            .iter()
            .any(|l| l.starts_with("that the reviewer is not the author")));
    }
}
