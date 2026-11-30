//! Turns one claim's standing at one deployed commit into an evidence record
//! of kind `runtime` (contract 2). The app's signed files go beside it as
//! logs, so anyone can re-check the app's own signature and counts.

use serde_json::{json, Value};

use vibecheck_core::bundle::canonical_bytes;
use vibecheck_core::claims::Claim as Defined;
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::{encode_public_key, key_id, sign};
use vibecheck_core::time::rfc3339_utc;

use crate::judge::{ClaimResult, Standing};

pub const SCHEMA: &str = "vibecheck/evidence/v1";

/// Where the record's facts come from.
pub struct Subject<'a> {
    pub repo: &'a str,
    pub commit: &'a str,
    pub tree_hash: &'a str,
    pub deps_sha256: &'a str,
    pub environment: &'a str,
    pub tool: &'a str,
}

/// One accepted app file, stored as `log_path`.
pub struct Source {
    pub log_path: String,
    pub sha256: String,
    pub key_id: String,
}

/// The record's canonical file bytes, signed by `key`, or why none is
/// written. Too few checks, or a silent probe, is `inconclusive`; nothing
/// observed at the commit writes no record.
pub fn build(
    defined: &Defined,
    result: &ClaimResult,
    subject: &Subject,
    sources: &[Source],
    produced_at_ms: u64,
    key: &ed25519_dalek::SigningKey,
) -> Result<Vec<u8>, String> {
    let seen = result
        .environments
        .get(subject.environment)
        .ok_or("nothing observed at this commit")?;
    let outcome = match result.standing {
        Standing::Holding => "holds",
        Standing::Contradicted => "broken",
        Standing::NotEnough => "inconclusive",
        Standing::NotObserved => return Err("nothing observed at this commit".into()),
    };
    if defined.says != result.says {
        return Err("claims.toml words the claim differently from the runtime claims".into());
    }
    let time = |ms| rfc3339_utc(ms).ok_or_else(|| format!("time {ms} out of range"));
    let mut record = json!({
        "schema": SCHEMA,
        "kind": "runtime",
        "claim": {"id": defined.id, "claim_sha256": defined.sha256()?, "says": defined.says},
        "subject": {
            "repo": subject.repo, "commit": subject.commit, "tree_hash": subject.tree_hash,
            "base_commit": Value::Null, "deps_sha256": subject.deps_sha256
        },
        "outcome": outcome,
        "strength": "observed",
        "produced_by": {"role": "runtime", "tool": subject.tool, "session": Value::Null},
        "produced_at": time(produced_at_ms)?,
        "body": {
            "deployed_commit": subject.commit,
            "window_start": time(seen.first_ms)?,
            "window_end": time(seen.last_ms)?,
            "observations": seen.checked,
            "violations": seen.violated,
            "samples": [],
            "environment": subject.environment,
            "min_observations": result.min_checks,
            "observed_as_worded": seen.checked_as_worded,
            "probes": seen.probes_reported,
            "sources": sources.iter().map(|s| json!({"log_path": s.log_path, "key_id": s.key_id})).collect::<Vec<_>>()
        },
        "logs": sources.iter().map(|s| json!({"path": s.log_path, "sha256": s.sha256})).collect::<Vec<_>>(),
        "not_proven": not_proven(result, subject.environment)
    });
    let unsigned = canonical_bytes(&record)?;
    let public = key.verifying_key();
    record["signature"] = json!({
        "alg": "ed25519",
        "key_id": key_id(&public),
        "public_key": encode_public_key(&public).trim_end(),
        "sig": sign(key, &unsigned),
    });
    let mut bytes = canonical_bytes(&record)?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn not_proven(result: &ClaimResult, environment: &str) -> Vec<String> {
    let mut lines = vec![
        "that the sentence and the evidence mean the same thing".to_string(),
        "that the record was not forged by something holding the producer's key".into(),
        "behavior outside the observed window and traffic".into(),
        "that the app recorded every check: counts held in memory are lost if a node crashes"
            .into(),
        "that no observations were deleted before export".into(),
    ];
    if environment != result.environment {
        lines.push(format!(
            "that the app behaves this way in {}: these observations come from {environment}",
            result.environment
        ));
    }
    lines.extend(
        result
            .not_covered
            .iter()
            .map(|n| format!("not covered: {n}")),
    );
    lines
}

/// The record's directory name, as the contract stores it.
pub fn record_sha256(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}
