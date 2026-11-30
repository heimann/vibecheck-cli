//! Claim `proof-tool-names-records-like-core` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use vibecheck_core::bundle::StepRecord;
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::evidence::{check, RawRecord};
use vibecheck_core::keys::signing_key_from_seed;
use vibecheck_proof::record::*;
use vibecheck_proof::run::store;

fn signed_test_record() -> (Record, Vec<u8>) {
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
    sign_record(&mut r, &signing_key_from_seed([6; 32])).unwrap();
    (r, log)
}

#[test]
fn a_record_vibecheck_proof_stores_is_filed_under_the_name_core_expects() {
    let (r, log) = signed_test_record();

    let root = std::env::temp_dir().join(format!("vibecheck-proof-name-{}", std::process::id()));
    if root.exists() {
        std::fs::remove_dir_all(&root).unwrap();
    }
    let rel = store(&root, &r, &log).unwrap();
    let dir = root.join(&rel);
    let raw = RawRecord {
        origin: rel.clone(),
        bytes: std::fs::read(dir.join(RECORD_FILE)).unwrap(),
        logs: BTreeMap::from([(
            LOG_PATH.to_string(),
            std::fs::read(dir.join(LOG_PATH)).unwrap(),
        )]),
        receipt: None,
    };
    let checked = check(&raw, &[]).unwrap();
    let name = rel.rsplit('/').next().unwrap().to_string();
    std::fs::remove_dir_all(&root).unwrap();
    if checked.record_sha256 != name {
        panic!(
            "CLAIM-FAILED: vibecheck-proof filed the record under {name}, but the core's checker names it {}",
            checked.record_sha256
        );
    }
}
