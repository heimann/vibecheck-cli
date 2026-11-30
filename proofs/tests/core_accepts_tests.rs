//! Claim `proof-tool-test-records-pass-core-checker` (claims.toml). Kept in
//! its own file so vibecheck can copy it onto the old code and see it fail.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use vibecheck_core::bundle::StepRecord;
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::evidence::{check, RawRecord};
use vibecheck_core::keys::signing_key_from_seed;
use vibecheck_proof::record::*;

#[test]
fn a_test_record_from_vibecheck_proof_passes_the_core_checker() {
    let log = b"test result: ok. 1 passed\n".to_vec();
    let step = StepRecord {
        id: "test".into(),
        kind: "test".into(),
        command: "cargo test".into(),
        required: true,
        exit_code: Some(0),
        signal: None,
        timed_out: false,
        log_limit_exceeded: false,
        duration_ms: 1,
        log_path: LOG_PATH.into(),
        log_sha256: sha256_hex(&log),
    };
    // The body exactly as vibecheck-proof writes it for a test.
    let body: TestBody = serde_json::from_value(serde_json::json!({ "after": step })).unwrap();
    let mut r = Record {
        schema: SCHEMA.into(),
        kind: "test".into(),
        claim: ClaimRef {
            id: "c".into(),
            claim_sha256: "a".repeat(64),
            says: "s".into(),
        },
        subject: Subject {
            repo: "r".into(),
            commit: "b".repeat(40),
            tree_hash: "c".repeat(40),
            base_commit: None,
            deps_sha256: "d".repeat(64),
        },
        outcome: "holds".into(),
        strength: Some("checked".into()),
        produced_by: ProducedBy {
            role: "agent".into(),
            tool: "t".into(),
            session: None,
        },
        produced_at: "2026-11-28T20:00:00Z".into(),
        body: serde_json::to_value(&body).unwrap(),
        logs: vec![LogRef {
            path: LOG_PATH.into(),
            sha256: sha256_hex(&log),
        }],
        not_proven: not_proven("test", &[]),
        signatures: vec![],
    };
    sign_record(&mut r, &signing_key_from_seed([5; 32])).unwrap();
    let raw = RawRecord {
        origin: "test".into(),
        bytes: file_bytes(&r).unwrap(),
        logs: BTreeMap::from([(LOG_PATH.to_string(), log)]),
        receipt: None,
    };
    if let Err(e) = check(&raw, &[]) {
        panic!("CLAIM-FAILED: the core's checker refused a vibecheck-proof test record: {e}");
    }
}
