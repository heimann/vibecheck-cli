//! Claim `gate-applies-claim-tables-to-verified-reviews` (claims.toml). Kept
//! in its own file so vibecheck can copy it onto the old code and see it fail
//! there. Its review records are built here from JSON, not by the testkit, so
//! the same file compiles on code from before reviews stated their runs.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::{json, Value};
use vibecheck_core::digest::sha256_hex;
use vibecheck_gate_core::claims::{parse, Defined};
use vibecheck_gate_core::evidence::{check, Valid};
use vibecheck_gate_core::graph::evaluate;
use vibecheck_gate_core::testkit::{self as kit, At};

/// The state the gate gives one claim with these records, under a
/// policy that trusts self-signed evidence, with ledger key(2) pinned.
fn state(claim_toml: &str, drafts: Vec<kit::Draft>) -> String {
    let policy =
        vibecheck_gate_core::policy::parse(b"version = 0\nserial = 1\ntrust = \"self-signed\"\n")
            .unwrap();
    let text = format!("version = 0\n[[claim]]\nid = \"a\"\nsays = \"x\"\n{claim_toml}");
    let claims = parse(text.as_bytes()).unwrap();
    let records: Vec<Valid> = drafts
        .into_iter()
        // A record the gate rejects counts for nothing, as in the gate itself.
        .filter_map(|mut d| {
            kit::sign_producer(&mut d, &kit::key(9));
            let pinned = vibecheck_core::keys::decode_public_key(&kit::public_b64(&kit::key(2)));
            check(&kit::raw(&d), &[pinned.unwrap()]).ok()
        })
        .collect();
    let (_, views) = evaluate(&policy, &claims, &[], &"2".repeat(40), &records);
    views[0].state.clone()
}

fn claim(claim_toml: &str) -> (Defined, At) {
    let text = format!("version = 0\n[[claim]]\nid = \"a\"\nsays = \"x\"\n{claim_toml}");
    let c = parse(text.as_bytes()).unwrap().remove(0);
    let at = At {
        commit: "1".repeat(40),
        tree: "2".repeat(40),
        deps: c.deps_sha256(&[]),
    };
    (c, at)
}

#[test]
fn only_differences_the_claim_declares_are_allowed() {
    let toml =
        "required_strength = \"shown_broadly\"\n[claim.compare]\ndeclared = [\"error_text\"]\n";
    let (c, at) = claim(toml);
    let ok = kit::comparison_draft(&c, &at, 200, &[("error_text", true)]);
    assert_eq!(
        state(toml, vec![ok]),
        "holds",
        "CLAIM-FAILED: a declared difference broke the claim"
    );
    // The tool marked a difference declared that the claim does not declare.
    let lie = kit::comparison_draft(&c, &at, 200, &[("output", true)]);
    assert_eq!(
        state(toml, vec![lie]),
        "broken",
        "CLAIM-FAILED: an undeclared category counted as declared"
    );
    // With no [claim.compare], no difference is allowed.
    let bare = "required_strength = \"shown_broadly\"\n";
    let (c, at) = claim(bare);
    let d = kit::comparison_draft(&c, &at, 200, &[("error_text", true)]);
    assert_eq!(
        state(bare, vec![d]),
        "broken",
        "CLAIM-FAILED: a difference counted with no [claim.compare]"
    );
    let (c, at) = claim(bare);
    assert_eq!(
        state(bare, vec![kit::comparison_draft(&c, &at, 200, &[])]),
        "holds",
        "CLAIM-FAILED: a comparison with no differences did not hold"
    );
}

#[test]
fn runtime_holds_only_as_the_claim_asks() {
    let toml = "required_strength = \"observed\"\n[claim.runtime]\nprobes = [\"row-click\"]\nmin_observations = 10\n";
    let (c, at) = claim(toml);
    let watched = |n: u64, probes: &[&str], env: &str, violations: u64| {
        let mut d = kit::runtime_draft(&c, &at, n, violations);
        d.value["body"]["probes"] = json!(probes);
        d.value["body"]["environment"] = json!(env);
        d
    };
    assert_eq!(
        state(toml, vec![watched(10, &["row-click"], "production", 0)]),
        "holds",
        "CLAIM-FAILED: runtime evidence the claim asks for did not hold"
    );
    assert_ne!(
        state(toml, vec![watched(9, &["row-click"], "production", 0)]),
        "holds",
        "CLAIM-FAILED: fewer observations than min_observations held"
    );
    assert_ne!(
        state(toml, vec![watched(10, &[], "production", 0)]),
        "holds",
        "CLAIM-FAILED: held with a probe that never reported"
    );
    assert_ne!(
        state(toml, vec![watched(10, &["row-click"], "staging", 0)]),
        "holds",
        "CLAIM-FAILED: staging counted as production"
    );
    // A violation seen anywhere breaks it, even next to holding evidence.
    let both = vec![
        watched(10, &["row-click"], "production", 0),
        watched(10, &["row-click"], "staging", 1),
    ];
    assert_eq!(
        state(toml, both),
        "broken",
        "CLAIM-FAILED: a violation outside production was ignored"
    );
}

const FAILED: &str = "test result: FAILED. 0 passed; 1 failed\n";
const PASSED: &str = "test result: ok. 1 passed; 0 failed\n";

fn set_log(d: &mut kit::Draft, path: &str, text: &str) {
    let sha = sha256_hex(text.as_bytes());
    let logs = d.value["logs"].as_array_mut().unwrap();
    logs.retain(|l| l["path"] != path);
    logs.push(json!({ "path": path, "sha256": sha }));
    d.logs.insert(path.to_string(), text.as_bytes().to_vec());
}

/// A review of `paths.len()` breaks, one per path, every one killed by the
/// claim's test. With `recomputable` it states how each run ended and its
/// clean run, so a reader can recompute every kill from the logs; without,
/// it is a record as written before reviews stated their runs.
/// With `verified`, it carries the author's bundle and both sessions,
/// verified under the pinned ledger; without, its sessions are names the
/// reviewer wrote itself.
fn review(c: &Defined, at: &At, paths: &[&str], recomputable: bool, verified: bool) -> kit::Draft {
    let mut d = kit::review_draft(c, at, paths.len(), 0);
    let body = d.value["body"].as_object_mut().unwrap();
    body.remove("clean");
    let mut mutants: Vec<Value> = body["mutants"].as_array().unwrap().clone();
    for (m, path) in mutants.iter_mut().zip(paths) {
        let m = m.as_object_mut().unwrap();
        m.remove("ended");
        m.insert("path".into(), json!(path));
        if recomputable {
            m.insert(
                "ended".into(),
                json!({ "exit_code": 1, "timed_out": false, "changed_tracked": false }),
            );
        }
    }
    d.value["body"]["mutants"] = json!(mutants.clone());
    for m in &mutants {
        let path = m["log_path"].as_str().unwrap().to_string();
        set_log(&mut d, &path, FAILED);
        let sha = sha256_hex(FAILED.as_bytes());
        for v in d.value["body"]["mutants"].as_array_mut().unwrap() {
            if v["log_path"] == path.as_str() {
                v["log_sha256"] = json!(sha);
            }
        }
    }
    d.value["logs"]
        .as_array_mut()
        .unwrap()
        .retain(|l| l["path"] != "logs/clean.log");
    d.logs.remove("logs/clean.log");
    if recomputable {
        set_log(&mut d, "logs/clean.log", PASSED);
        d.value["body"]["clean"] = json!({
            "exit_code": 0, "timed_out": false, "log_path": "logs/clean.log",
            "log_sha256": sha256_hex(PASSED.as_bytes()),
        });
    }
    if verified {
        return kit::with_verified_sessions(d, at, &kit::key(2));
    }
    d
}

#[test]
fn review_holds_only_from_verified_sessions_when_rechecked_and_inside_mutate() {
    let toml = "required_strength = \"reviewed\"\n[claim.review]\nmutate = [\"src/x\"]\n";
    let (c, at) = claim(toml);
    assert_ne!(
        state(
            toml,
            vec![review(&c, &at, &["src/x", "src/x", "src/x"], true, false)]
        ),
        "holds",
        "CLAIM-FAILED: a review with self-named sessions held"
    );
    assert_ne!(
        state(
            toml,
            vec![review(&c, &at, &["src/x", "src/x", "src/x"], false, true)]
        ),
        "holds",
        "CLAIM-FAILED: a review whose breaks cannot be recomputed held"
    );
    assert_eq!(
        state(
            toml,
            vec![review(&c, &at, &["src/x", "src/x", "src/x"], true, true)]
        ),
        "holds",
        "CLAIM-FAILED: a rechecked review inside mutate from verified sessions did not hold"
    );
    assert_ne!(
        state(
            toml,
            vec![review(
                &c,
                &at,
                &["src/x", "src/other.rs", "src/x"],
                true,
                true
            )]
        ),
        "holds",
        "CLAIM-FAILED: a break outside mutate counted as review"
    );
}
