//! in-toto Statements (v1) in DSSE envelopes, built from accepted bundles.
//!
//! Three statements per bundle:
//! - the vibecheck run itself, carrying the signed bundle verbatim, so the
//!   producer's own signature can be re-checked from the statement alone;
//! - an in-toto test-result (v0.1) about the attested tree;
//! - SLSA Provenance (v1) for the bundle file, with the logs as byproducts.
//!
//! The exporter signs the envelopes. That signature says who assembled the
//! pack and that it was not edited since; it adds nothing to what the
//! producer's bundle shows.

use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, Attestation, StepRecord, Verdict, BUNDLE_FILE};
use vibecheck_core::digest::{base64_encode, sha256_hex};
use vibecheck_core::flow::show::not_proven;
use vibecheck_core::keys::{key_id, sign};

pub const STATEMENT_TYPE: &str = "https://in-toto.io/Statement/v1";
pub const PAYLOAD_TYPE: &str = "application/vnd.in-toto+json";
pub const TEST_RESULT: &str = "https://in-toto.io/attestation/test-result/v0.1";
pub const SLSA_PROVENANCE: &str = "https://slsa.dev/provenance/v1";
const DOCS: &str = "https://github.com/heimann/vibecheck-cli/blob/main/compliance/predicates";

pub fn run_predicate() -> String {
    format!("{DOCS}/run-v0.md")
}

pub fn pack_predicate() -> String {
    format!("{DOCS}/audit-pack-v0.md")
}

pub fn build_type() -> String {
    format!("{DOCS}/verify-build-type-v0.md")
}

/// DSSE pre-authentication encoding, v1.
pub fn pae(payload_type: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = format!(
        "DSSEv1 {} {payload_type} {} ",
        payload_type.len(),
        payload.len()
    )
    .into_bytes();
    out.extend_from_slice(payload);
    out
}

/// A DSSE envelope over the canonical bytes of `statement`.
pub fn envelope(statement: &Value, key: &SigningKey) -> Result<Value, String> {
    let payload = canonical_bytes(statement)?;
    let sig = sign(key, &pae(PAYLOAD_TYPE, &payload));
    Ok(json!({
        "payload": base64_encode(&payload),
        "payloadType": PAYLOAD_TYPE,
        "signatures": [{"keyid": key_id(&key.verifying_key()), "sig": sig}],
    }))
}

/// What the bundle covers: the attested tree, and the commit it was made from.
fn subjects(b: &Attestation) -> Value {
    json!([
        {
            "name": "tree attested (the commit's tree without .vibecheck/)",
            "digest": {"gitTree": b.subject.tree_hash},
        },
        {
            "name": "commit the run was made from",
            "digest": {"gitCommit": b.subject.head_commit},
        },
    ])
}

pub fn not_proven_lines(b: &Attestation) -> Vec<String> {
    not_proven(b)
        .lines()
        .filter_map(|l| l.strip_prefix("  - "))
        .map(str::to_string)
        .collect()
}

/// The run, losslessly: the producer-signed bundle, its logs by hash, and
/// what the exporter checked.
pub fn run_statement(
    bundle_value: &Value,
    b: &Attestation,
    logs: &BTreeMap<String, Vec<u8>>,
    sources: &[String],
) -> Value {
    let log_list: Vec<Value> = logs
        .iter()
        .map(|(path, bytes)| json!({"path": path, "sha256": sha256_hex(bytes), "bytes": bytes.len()}))
        .collect();
    json!({
        "_type": STATEMENT_TYPE,
        "subject": subjects(b),
        "predicateType": run_predicate(),
        "predicate": {
            "attestation": bundle_value,
            "logs": log_list,
            "found_at": sources,
            "exporter_checked": [
                "canonical form and known fields only",
                "producer signature against the public key in the bundle",
                "result recomputed from the recorded steps",
                "every log present and matching its hash",
                "the run was clean (not dirty, no step changed tracked files)",
            ],
            "not_proven": not_proven_lines(b),
        },
    })
}

fn step_id(s: &StepRecord) -> String {
    format!("{} ({})", s.id, s.kind)
}

fn succeeded(s: &StepRecord) -> bool {
    s.exit_code == Some(0) && !s.timed_out && !s.log_limit_exceeded
}

/// in-toto test-result v0.1. `WARNED` means the run passed but an optional
/// check failed; the test-result format has no place for exit codes or logs,
/// so those stay in the run statement.
pub fn test_result_statement(b: &Attestation) -> Value {
    let steps: Vec<&StepRecord> = b.all_steps();
    let passed: Vec<String> = steps
        .iter()
        .filter(|s| succeeded(s))
        .map(|s| step_id(s))
        .collect();
    let warned: Vec<String> = steps
        .iter()
        .filter(|s| !succeeded(s) && !s.required)
        .map(|s| step_id(s))
        .collect();
    let failed: Vec<String> = steps
        .iter()
        .filter(|s| !succeeded(s) && s.required)
        .map(|s| step_id(s))
        .collect();
    let result = match (b.result, warned.is_empty()) {
        (Verdict::Fail, _) => "FAILED",
        (Verdict::Pass, true) => "PASSED",
        (Verdict::Pass, false) => "WARNED",
    };
    json!({
        "_type": STATEMENT_TYPE,
        "subject": subjects(b),
        "predicateType": TEST_RESULT,
        "predicate": {
            "result": result,
            "configuration": [{
                "name": "vibecheck.toml",
                "digest": {"sha256": b.environment.config_sha256},
                "annotations": {"changed_since_base": b.change.config_changed},
            }],
            "passedTests": passed,
            "warnedTests": warned,
            "failedTests": failed,
        },
    })
}

/// SLSA Provenance v1 for `attestation.json`: how the record was made. It
/// claims no SLSA Build level; see predicates/verify-build-type-v0.md.
pub fn provenance_statement(
    bundle_sha256: &str,
    b: &Attestation,
    logs: &BTreeMap<String, Vec<u8>>,
) -> Value {
    let byproducts: Vec<Value> = logs
        .iter()
        .map(|(path, bytes)| json!({"name": path, "digest": {"sha256": sha256_hex(bytes)}}))
        .collect();
    let steps: Vec<Value> = b
        .setup
        .iter()
        .chain(b.checks.iter())
        .map(|s| json!({"id": s.id, "kind": s.kind, "command": s.command, "required": s.required}))
        .collect();
    json!({
        "_type": STATEMENT_TYPE,
        "subject": [{"name": BUNDLE_FILE, "digest": {"sha256": bundle_sha256}}],
        "predicateType": SLSA_PROVENANCE,
        "predicate": {
            "buildDefinition": {
                "buildType": build_type(),
                "externalParameters": {
                    "head_commit": b.subject.head_commit,
                    "base_commit": b.subject.base_commit,
                    "config_sha256": b.environment.config_sha256,
                },
                "internalParameters": {
                    "steps": steps,
                    "env_passed": b.environment.env_passed,
                    "caches_shared": b.environment.caches_shared,
                    "platform": b.environment.platform,
                },
                "resolvedDependencies": [
                    {"name": "source tree", "digest": {"gitTree": b.subject.tree_hash}},
                    {
                        "uri": format!("git+{}", b.subject.repo),
                        "digest": {"gitCommit": b.subject.head_commit},
                        "annotations": {"uri_self_reported": true},
                    },
                ],
            },
            "runDetails": {
                "builder": {
                    "id": format!("urn:vibecheck:local-signer:{}", b.signature.key_id),
                    "version": {"vibecheck": b.environment.vibecheck_version},
                },
                "metadata": {
                    "invocationId": bundle_sha256,
                    "startedOn": b.started_at,
                    "finishedOn": b.finished_at,
                },
                "byproducts": byproducts,
            },
        },
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn pae_matches_the_dsse_test_vector() {
        assert_eq!(
            super::pae("http://example.com/HelloWorld", b"hello world"),
            b"DSSEv1 29 http://example.com/HelloWorld 11 hello world"
        );
    }
}
