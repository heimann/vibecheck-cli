//! Claim `proved-needs-second-witness` (claims.toml). Kept in its own file
//! so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use vibecheck_proof::claims::parse;
use vibecheck_proof::record::{ClaimRef, ProducedBy, Record, Subject, Verdict};
use vibecheck_proof::status::{evaluate, Current, Found};

const CLAIM: &str = r#"
version = 0
[[claim]]
id = "c"
says = "Reads need consent."
depends_on = ["core/**"]
required_strength = "proved"
[claim.test]
run = "./verify.sh core"
already_true = true
kind = "proof"
[claim.proof]
crate = "core"
functions = ["core::read"]
"#;

fn record(kind: &str, claim_sha256: &str, deps: &str, outcome: &str, at: &str) -> Record {
    Record {
        schema: "vibecheck/evidence/v1".into(),
        kind: kind.into(),
        claim: ClaimRef {
            id: "c".into(),
            claim_sha256: claim_sha256.into(),
            says: "s".into(),
        },
        subject: Subject {
            repo: "r".into(),
            commit: "b".repeat(40),
            tree_hash: "c".repeat(40),
            base_commit: None,
            deps_sha256: deps.into(),
        },
        outcome: outcome.into(),
        strength: None,
        produced_by: ProducedBy {
            role: "agent".into(),
            tool: "t".into(),
            session: None,
        },
        produced_at: at.into(),
        body: serde_json::json!({}),
        logs: vec![],
        not_proven: vec![],
        signatures: vec![],
    }
}

fn verdict(outcome: &'static str, strength: Option<&'static str>) -> Verdict {
    Verdict {
        outcome,
        strength,
        why_not: vec![],
    }
}

fn state(found: Vec<(Record, Verdict)>) -> String {
    let claims = parse(CLAIM).unwrap();
    let hash = claims[0].claim_sha256().unwrap();
    let cur = Current {
        claim_sha256: hash,
        deps_sha256: "d".repeat(64),
        inputs: vec![],
    };
    let found = found
        .into_iter()
        .enumerate()
        .map(|(i, rv)| Found {
            dir: format!("r{i}"),
            checked: Ok(rv),
        })
        .collect();
    let current = BTreeMap::from([("c".to_string(), cur)]);
    let found = BTreeMap::from([("c".to_string(), found)]);
    evaluate(&claims, &current, &found, None)[0]
        .state
        .to_string()
}

#[test]
fn a_proved_claim_needs_an_independent_witness_at_the_same_files() {
    let hash = parse(CLAIM).unwrap()[0].claim_sha256().unwrap();
    let deps = "d".repeat(64);
    let proof = || {
        (
            record("proof", &hash, &deps, "holds", "2026-11-28T20:00:00Z"),
            verdict("holds", Some("proved")),
        )
    };
    let test = |deps: &str, outcome: &'static str| {
        let strength = (outcome == "holds").then_some("checked");
        (
            record("test", &hash, deps, outcome, "2026-11-28T20:00:01Z"),
            verdict(outcome, strength),
        )
    };

    let alone = state(vec![proof()]);
    assert_eq!(
        alone, "weak",
        "CLAIM-FAILED: a proof alone made the claim {alone}"
    );

    let with = state(vec![proof(), test(&deps, "holds")]);
    assert_eq!(
        with, "holds",
        "CLAIM-FAILED: a proof with a holding witness was {with}"
    );

    let elsewhere = state(vec![proof(), test(&"e".repeat(64), "holds")]);
    assert_eq!(
        elsewhere, "weak",
        "CLAIM-FAILED: a witness at other files counted ({elsewhere})"
    );

    let failing = state(vec![proof(), test(&deps, "broken")]);
    assert_eq!(
        failing, "broken",
        "CLAIM-FAILED: a failing witness left the claim {failing}"
    );
}
