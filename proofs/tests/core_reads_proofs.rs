//! Claim `every-reader-checks-the-whole-proof` (claims.toml). Kept in its
//! own file so vibecheck can copy it onto the old code and see it fail there.
//! The records go through the core's checker, the one verify, the gate and
//! the audit pack share, not through vibecheck-proof's own.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use serde_json::{json, Value};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::evidence::{check, RawRecord};
use vibecheck_core::keys::signing_key_from_seed;
use vibecheck_proof::record::*;
use vibecheck_proof::verus_log::{END, START, STRICT_COMMAND};

const STMT: &str = "pub fn read_record() ensures consented";

fn verus_log(ok: bool) -> String {
    format!(
        "{STRICT_COMMAND}   (in x)\n{START}\n{}\n{END}\n",
        json!({
            "verification-results": {"success": ok, "verified": 5, "errors": if ok {0} else {1},
                "encountered-error": !ok, "encountered-vir-error": false},
            "verus": {"version": "v", "commit": "c"},
            "times-ms": {"smt": {"smt-run-module-times": [{"function-breakdown": [
                {"function": "h::Store::read_record", "success": ok}]}]}}
        })
    )
}

fn after(log: &str) -> Value {
    json!({
        "id": "proof", "kind": "proof", "command": "./scripts/verus-verify.sh x",
        "required": true, "exit_code": 0, "signal": null, "timed_out": false,
        "log_limit_exceeded": false, "duration_ms": 1, "log_path": LOG_PATH,
        "log_sha256": sha256_hex(log.as_bytes()),
    })
}

/// A full proof body, built from JSON so this file also compiles on old code.
fn full(log: &str, proved: bool, pinned: &str, assumed: &[&str]) -> Value {
    json!({
        "after": after(log),
        "checker": {"name": "verus", "version": "v", "commit": "c", "strict": true,
            "success": proved, "verified": 5, "errors": if proved {0} else {1}},
        "functions": [{"name": "h::Store::read_record", "proved": proved}],
        "statement": STMT,
        "statement_sha256": sha256_hex(STMT.as_bytes()),
        "statement_pinned": pinned,
        "assumed": assumed,
        "unchecked": [],
        "inputs": [],
    })
}

/// What the core says about a record its producer labelled `outcome`.
fn core(log: &str, body: Value, outcome: &str, strength: Option<&str>, np: &[String]) -> String {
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
        outcome: outcome.into(),
        strength: strength.map(str::to_string),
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
        not_proven: np.to_vec(),
        signatures: vec![],
    };
    sign_record(&mut r, &signing_key_from_seed([3; 32])).unwrap();
    let raw = RawRecord {
        origin: "test".into(),
        bytes: file_bytes(&r).unwrap(),
        logs: BTreeMap::from([(LOG_PATH.to_string(), log.as_bytes().to_vec())]),
        receipt: None,
    };
    match check(&raw, &[]) {
        Ok(v) => format!(
            "{} {}",
            v.outcome.as_str(),
            v.strength.map(|s| s.as_str()).unwrap_or("-")
        ),
        Err(_) => "rejected".into(),
    }
}

#[test]
fn a_proof_counts_only_for_the_pinned_statement_its_log_proves() {
    let good = verus_log(true);
    let np = not_proven("proof", &[]);
    let proved = Some("proved");

    let bare = core(&good, json!({"after": after(&good)}), "holds", proved, &np);
    assert_eq!(
        bare, "rejected",
        "CLAIM-FAILED: a proof record with only a clean exit counted as {bare}"
    );

    let pin = sha256_hex(STMT.as_bytes());
    let clean = core(&good, full(&good, true, &pin, &[]), "holds", proved, &np);
    assert_eq!(
        clean, "holds proved",
        "CLAIM-FAILED: a clean pinned proof did not count"
    );

    let other = "e".repeat(64);
    let repinned = core(&good, full(&good, true, &other, &[]), "holds", proved, &np);
    assert_eq!(
        repinned, "rejected",
        "CLAIM-FAILED: a proof of another statement than the pin was accepted as proved"
    );
    let honest = core(
        &good,
        full(&good, true, &other, &[]),
        "inconclusive",
        None,
        &np,
    );
    assert_eq!(honest, "inconclusive -", "CLAIM-FAILED: {honest}");

    let failed = verus_log(false);
    let mut lie = full(&failed, false, &pin, &[]);
    lie["functions"][0]["proved"] = json!(true);
    let lied = core(&failed, lie, "inconclusive", None, &np);
    assert_eq!(
        lied, "rejected",
        "CLAIM-FAILED: a record saying more than its Verus log was accepted"
    );

    let trust = "the caller passed a consented row";
    let hidden = core(
        &good,
        full(&good, true, &pin, &[trust]),
        "holds",
        proved,
        &np,
    );
    assert_eq!(
        hidden, "rejected",
        "CLAIM-FAILED: a proof that hides what it assumed was accepted"
    );
    let named = not_proven("proof", &[trust.to_string()]);
    let shown = core(
        &good,
        full(&good, true, &pin, &[trust]),
        "holds",
        proved,
        &named,
    );
    assert_eq!(shown, "holds proved", "CLAIM-FAILED: {shown}");
}
