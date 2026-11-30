//! Claim `review-break-results-are-recomputed-and-need-verified-sessions`
//! (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]
use std::collections::BTreeMap;

use serde_json::{json, Value};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::evidence::{check, RawRecord};
use vibecheck_core::keys::signing_key_from_seed;

const CLEAN_LOG: &str = "Result: 1/1 passed\n";
const SHELL_FAIL: &str = "Result: 0/1 passed\n";
const EXIT_ONLY: &str = "which assertion caught a break where only the test's exit code shows it failed; its log does not say";

/// A review record of one break, signed, with its two logs. `ended` and
/// `clean` go in only when given, as a record written before they existed.
fn record(result: &str, exit: i32, log: &str, states_runs: bool, exit_line: bool) -> RawRecord {
    let mut not_proven = vec![
        "that the sentence and the evidence mean the same thing",
        "that the record was not forged by something holding the producer's key",
        "that the mutants tried are the ones that matter",
    ];
    if exit_line {
        not_proven.push(EXIT_ONLY);
    }
    let mut mutant = json!({
        "path": "price.py", "description": "line 2 of price.py",
        "patch_sha256": "a".repeat(64), "result": result,
        "killed_by": (result == "killed").then_some("sh test.sh"),
        "log_path": "logs/m001.log", "log_sha256": sha256_hex(log.as_bytes()),
    });
    let mut body = json!({
        "mutants": [], "author_session": "author", "reviewer_session": "reviewer",
        "same_session": false, "reviewer_notes": [],
    });
    if states_runs {
        mutant["ended"] =
            json!({ "exit_code": exit, "timed_out": false, "changed_tracked": false });
        body["clean"] = json!({ "exit_code": 0, "timed_out": false,
            "log_path": "logs/clean.log", "log_sha256": sha256_hex(CLEAN_LOG.as_bytes()) });
    }
    body["mutants"] = json!([mutant]);
    let killed = result == "killed" && states_runs;
    let survived = result == "survived";
    let (outcome, strength): (&str, Value) = match (survived, killed) {
        (true, _) => ("broken", Value::Null),
        (false, true) => ("holds", json!("reviewed")),
        _ => ("inconclusive", Value::Null),
    };
    let v = json!({
        "schema": "vibecheck/evidence/v1", "kind": "review",
        "claim": { "id": "discount", "claim_sha256": "b".repeat(64), "says": "Orders of 100 or more get 10 off." },
        "subject": { "repo": "", "commit": "c".repeat(40), "tree_hash": "d".repeat(40),
                     "base_commit": "e".repeat(40), "deps_sha256": "f".repeat(64) },
        "outcome": outcome, "strength": strength,
        "produced_by": { "role": "reviewer", "tool": "vibecheck-reviewer 0.1.0", "session": "reviewer" },
        "produced_at": "2026-11-29T00:00:00.000Z",
        "body": body,
        "logs": [
            { "path": "logs/clean.log", "sha256": sha256_hex(CLEAN_LOG.as_bytes()) },
            { "path": "logs/m001.log", "sha256": sha256_hex(log.as_bytes()) },
        ],
        "not_proven": not_proven,
    });
    let bytes = vibecheck_reviewer::review::signed(v, &signing_key_from_seed([7; 32])).unwrap();
    RawRecord {
        origin: "test".into(),
        bytes,
        logs: BTreeMap::from([
            ("logs/clean.log".to_string(), CLEAN_LOG.as_bytes().to_vec()),
            ("logs/m001.log".to_string(), log.as_bytes().to_vec()),
        ]),
        receipt: None,
    }
}

#[test]
fn each_break_is_recomputed_and_self_named_sessions_never_hold() {
    // A shell test that exits 1 on the break catches it, without a runner's
    // summary, and the record must say its log does not name the assertion.
    let caught = check(&record("killed", 1, SHELL_FAIL, true, true), &[]);
    let Ok(caught) = caught else {
        panic!("CLAIM-FAILED: a break a plain shell test caught was refused: {caught:?}");
    };
    // Its sessions are names the reviewer wrote itself, so it cannot hold.
    assert_eq!(
        caught.outcome.as_str(),
        "inconclusive",
        "CLAIM-FAILED: a review with self-named sessions held: {caught:?}"
    );
    assert_eq!(caught.killed_paths, ["price.py"], "CLAIM-FAILED");
    let unsaid = check(&record("killed", 1, SHELL_FAIL, true, false), &[]);
    assert!(
        unsaid
            .as_ref()
            .is_err_and(|e| e.contains("not_proven leaves out")),
        "CLAIM-FAILED: an exit-code-only catch need not say what it leaves out: {unsaid:?}"
    );
    // Labels the logs contradict are refused, never corrected.
    for (label, exit) in [
        ("killed", 0),
        ("survived", 1),
        ("unclear", 1),
        ("killed", 137),
    ] {
        let r = check(&record(label, exit, SHELL_FAIL, true, true), &[]);
        assert!(
            r.is_err(),
            "CLAIM-FAILED: a break labelled {label} after exit {exit} was accepted"
        );
    }
    // A record without its clean run: no kill is believed, a survivor still breaks.
    let old = check(&record("killed", 1, SHELL_FAIL, false, true), &[]);
    let Ok(old) = old else {
        panic!("an old-shape record was refused: {old:?}");
    };
    assert!(
        old.outcome.as_str() == "inconclusive" && old.killed_paths.is_empty(),
        "CLAIM-FAILED: an unrecomputable kill counted: {old:?}"
    );
    let old_survivor = check(&record("survived", 0, CLEAN_LOG, false, false), &[]).unwrap();
    assert_eq!(old_survivor.outcome.as_str(), "broken");
}
