//! Claim `proof-evidence-cannot-be-faked` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use vibecheck_core::bundle::StepRecord;
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::signing_key_from_seed;
use vibecheck_proof::record::*;
use vibecheck_proof::verus_log::{END, START, STRICT_COMMAND};

fn verus_log(ok: bool, strict: bool) -> String {
    let cmd = if strict {
        STRICT_COMMAND
    } else {
        "+ cargo verus focus"
    };
    format!(
        "{cmd}   (in x)\n{START}\n{}\n{END}\n",
        serde_json::json!({
            "verification-results": {"success": ok, "verified": 5, "errors": if ok {0} else {1},
                "encountered-error": !ok, "encountered-vir-error": false},
            "verus": {"version": "v", "commit": "c"},
            "times-ms": {"smt": {"smt-run-module-times": [{"function-breakdown": [
                {"function": "h::Store::read_record", "success": ok}]}]}}
        })
    )
}

fn body(log: &str, ok: bool, strict: bool, statement: &str, pinned: &str) -> serde_json::Value {
    let b = ProofBody {
        after: StepRecord {
            id: "proof".into(),
            kind: "proof".into(),
            command: "./scripts/verus-verify.sh x".into(),
            required: true,
            exit_code: Some(if ok { 0 } else { 1 }),
            signal: None,
            timed_out: false,
            log_limit_exceeded: false,
            duration_ms: 1,
            log_path: LOG_PATH.into(),
            log_sha256: sha256_hex(log.as_bytes()),
        },
        checker: Checker {
            name: "verus".into(),
            version: "v".into(),
            commit: "c".into(),
            strict,
            success: ok,
            verified: 5,
            errors: if ok { 0 } else { 1 },
        },
        functions: vec![FunctionResult {
            name: "h::Store::read_record".into(),
            proved: ok,
        }],
        statement: statement.into(),
        statement_sha256: sha256_hex(statement.as_bytes()),
        statement_pinned: Some(pinned.into()),
        assumed: vec![],
        unchecked: vec![],
        inputs: vec![],
    };
    serde_json::to_value(b).unwrap()
}

fn signed(log: &str, body: serde_json::Value) -> Vec<u8> {
    let v = recompute("proof", &body, log).unwrap();
    let mut r = Record {
        schema: SCHEMA.into(),
        kind: "proof".into(),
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
        outcome: v.outcome.into(),
        strength: v.strength.map(str::to_string),
        produced_by: ProducedBy {
            role: "agent".into(),
            tool: "t".into(),
            session: None,
        },
        produced_at: "2026-11-28T20:00:00Z".into(),
        body,
        logs: vec![LogRef {
            path: LOG_PATH.into(),
            sha256: sha256_hex(log.as_bytes()),
        }],
        not_proven: not_proven("proof", &[]),
        signatures: vec![],
    };
    sign_record(&mut r, &signing_key_from_seed([3; 32])).unwrap();
    file_bytes(&r).unwrap()
}

#[test]
fn only_a_clean_strict_proof_of_the_pinned_statement_counts() {
    let stmt = "pub fn read_record() ensures consented";
    let pin = sha256_hex(stmt.as_bytes());
    let good = verus_log(true, true);
    let bytes = signed(&good, body(&good, true, true, stmt, &pin));
    let (_, v) = check(&bytes, &|_| Some(good.clone().into_bytes())).unwrap();
    assert_eq!(
        v.strength,
        Some("proved"),
        "CLAIM-FAILED: a clean proof was not counted"
    );

    let edited = good.replace("\"verified\":5", "\"verified\":6");
    assert!(
        check(&bytes, &|_| Some(edited.clone().into_bytes())).is_err(),
        "CLAIM-FAILED: an edited proof log still counted"
    );

    let failed = verus_log(false, true);
    let mut lie = body(&failed, false, true, stmt, &pin);
    lie["functions"][0]["proved"] = serde_json::json!(true);
    assert!(
        recompute("proof", &lie, &failed).is_err(),
        "CLAIM-FAILED: a record claiming more than its log was accepted"
    );

    let weaker = "pub fn read_record() ensures true";
    let v = recompute("proof", &body(&good, true, true, weaker, &pin), &good).unwrap();
    assert_eq!(
        v.strength, None,
        "CLAIM-FAILED: a changed statement still counted as proved"
    );

    let lax = verus_log(true, false);
    let v = recompute("proof", &body(&lax, true, false, stmt, &pin), &lax).unwrap();
    assert_eq!(
        v.strength, None,
        "CLAIM-FAILED: a proof without --no-cheating counted"
    );
}
