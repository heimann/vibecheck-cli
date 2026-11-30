//! Builders for signed records, receipts, policies and approvals, for the
//! simulator and the shell's end-to-end tests. Not used by the gate itself.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes, StepRecord};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::{encode_public_key, key_id, sign, signing_key_from_seed};
use vibecheck_core::receipt::{
    ENTRY_SCHEMA, RECEIPT_FILE, RERUN_ENTRY_SCHEMA, SCHEMA as RECEIPT_SCHEMA, TREE_HEAD_SCHEMA,
    WORDS,
};

use crate::claims::Defined;
use crate::evidence::{
    RawRecord, NP_FORGED, NP_HERMETIC, NP_MEANING, NP_MUTANTS, NP_WINDOW, RECORD_FILE, SCHEMA,
};
use crate::load::EVIDENCE_DIR;
use crate::policy::{approval_message, policy_message, APPROVAL_SCHEMA};

pub fn key(seed: u8) -> SigningKey {
    signing_key_from_seed([seed; 32])
}

pub fn public_b64(k: &SigningKey) -> String {
    encode_public_key(&k.verifying_key()).trim_end().to_string()
}

pub fn key_hex(k: &SigningKey) -> String {
    key_id(&k.verifying_key())
}

/// What a record is about.
#[derive(Clone, Debug)]
pub struct At {
    pub commit: String,
    pub tree: String,
    pub deps: String,
}

pub fn step(id: &str, command: &str, exit_code: i32, log: &[u8]) -> StepRecord {
    StepRecord {
        id: id.into(),
        kind: "test".into(),
        command: command.into(),
        required: true,
        exit_code: Some(exit_code),
        signal: None,
        timed_out: false,
        log_limit_exceeded: false,
        duration_ms: 10,
        log_path: format!("logs/{id}.log"),
        log_sha256: sha256_hex(log),
    }
}

/// A record value (signed once `sign_producer` ran), its logs, its receipt.
#[derive(Clone)]
pub struct Draft {
    pub value: Value,
    pub logs: BTreeMap<String, Vec<u8>>,
    pub receipt: Option<Vec<u8>>,
}

fn envelope(k: &SigningKey) -> Value {
    json!({"alg": "ed25519", "key_id": key_hex(k), "public_key": public_b64(k), "sig": ""})
}

/// Signs `v` in the contract's one envelope: `signature` over the rest.
fn sign_envelope(v: &mut Value, k: &SigningKey) {
    v["signature"] = envelope(k);
    let sig = sign(k, &signing_bytes(v).unwrap());
    v["signature"]["sig"] = json!(sig);
}

#[allow(clippy::too_many_arguments)]
fn draft(
    kind: &str,
    claim: &Defined,
    at: &At,
    outcome: &str,
    strength: Option<&str>,
    body: Value,
    logs: Vec<(String, Vec<u8>)>,
) -> Draft {
    let mut not_proven = vec![NP_MEANING, NP_FORGED];
    match kind {
        "test" | "simulation" => not_proven.push(NP_HERMETIC),
        "review" => not_proven.push(NP_MUTANTS),
        "runtime" => not_proven.push(NP_WINDOW),
        _ => {}
    }
    let refs: Vec<Value> = logs
        .iter()
        .map(|(p, b)| json!({"path": p, "sha256": sha256_hex(b)}))
        .collect();
    let value = json!({
        "schema": SCHEMA,
        "kind": kind,
        "claim": {"id": claim.id(), "claim_sha256": claim.claim_sha256, "says": claim.def.says},
        "subject": {
            "repo": "sim://repo",
            "commit": at.commit,
            "tree_hash": at.tree,
            "base_commit": null,
            "deps_sha256": at.deps,
        },
        "outcome": outcome,
        "strength": strength,
        "produced_by": {"role": "agent", "tool": "vibecheck-gate testkit", "session": null},
        "produced_at": "2026-11-28T20:00:00Z",
        "body": body,
        "logs": refs,
        "not_proven": not_proven,
        "signature": {"alg": "ed25519", "key_id": "", "public_key": "", "sig": ""},
    });
    Draft {
        value,
        logs: logs.into_iter().collect(),
        receipt: None,
    }
}

/// A test record: its command passes on this code, or fails with an assertion.
pub fn test_draft(claim: &Defined, at: &At, passes: bool) -> Draft {
    let command = claim.def.run().to_string();
    let log = if passes {
        b"ok\n".to_vec()
    } else {
        b"AssertionError: no\n".to_vec()
    };
    let after = step("after", &command, if passes { 0 } else { 1 }, &log);
    let body = json!({"after": after, "before": null, "fails_with": null, "matched_line": null});
    let (outcome, strength) = if passes {
        ("holds", Some("checked"))
    } else {
        ("broken", None)
    };
    draft(
        "test",
        claim,
        at,
        outcome,
        strength,
        body,
        vec![("logs/after.log".into(), log)],
    )
}

/// A test record that also shows the test failing on the old code.
pub fn shown_draft(claim: &Defined, at: &At) -> Draft {
    let command = claim.def.run().to_string();
    let fails = claim
        .def
        .fails_with()
        .unwrap_or("AssertionError")
        .to_string();
    let before_log = format!("{fails}: expected link\n").into_bytes();
    let after = step("after", &command, 0, b"ok\n");
    let before = step("before", &command, 1, &before_log);
    let body = json!({
        "after": after, "before": before, "fails_with": fails,
        "matched_line": format!("{fails}: expected link"),
    });
    let logs = vec![
        ("logs/after.log".into(), b"ok\n".to_vec()),
        ("logs/before.log".into(), before_log),
    ];
    draft("test", claim, at, "holds", Some("shown"), body, logs)
}

/// Production watched the running code: some observations, some violations.
pub fn runtime_draft(claim: &Defined, at: &At, observations: u64, violations: u64) -> Draft {
    let source = format!("{observations} checks, {violations} violated\n").into_bytes();
    let body = json!({
        "deployed_commit": at.commit,
        "environment": "production",
        "window_start": "2026-11-28T20:00:00Z",
        "window_end": "2026-11-28T20:05:00Z",
        "observations": observations,
        "observed_as_worded": observations,
        "violations": violations,
        "min_observations": 1,
        "probes": [],
        "samples": [],
        "sources": [{"log_path": "sources/app.log", "key_id": "0".repeat(64)}],
    });
    let (outcome, strength) = if violations > 0 {
        ("broken", Some("observed"))
    } else {
        ("holds", Some("observed"))
    };
    let logs = vec![("sources/app.log".into(), source)];
    draft("runtime", claim, at, outcome, strength, body, logs)
}

/// A reviewer broke the code on purpose; `survivors` of its breaks were not caught.
pub fn review_draft(claim: &Defined, at: &At, mutants: usize, survivors: usize) -> Draft {
    let mut logs = Vec::new();
    let list: Vec<Value> = (0..mutants)
        .map(|i| {
            let killed = i >= survivors;
            // Runner summaries, so each kill says which test noticed it.
            let log = if killed {
                format!("mutant {i}\ntest result: FAILED. 0 passed; 1 failed\n")
            } else {
                format!("mutant {i}\ntest result: ok. 1 passed; 0 failed\n")
            };
            let path = format!("logs/mutant-{i}.log");
            let v = json!({
                "path": "src/x", "description": format!("mutant {i}"),
                "patch_sha256": sha256_hex(format!("{i}").as_bytes()),
                "result": if killed { "killed" } else { "survived" },
                "killed_by": if killed { Some(claim.def.run()) } else { None },
                "log_path": path, "log_sha256": sha256_hex(log.as_bytes()),
                "ended": { "exit_code": if killed { 101 } else { 0 }, "timed_out": false,
                           "changed_tracked": false },
            });
            logs.push((path, log.into_bytes()));
            v
        })
        .collect();
    let clean = "test result: ok. 1 passed; 0 failed\n";
    let body = json!({
        "mutants": list, "author_session": "author", "reviewer_session": "reviewer",
        "same_session": false, "reviewer_notes": [],
        "clean": { "exit_code": 0, "timed_out": false, "log_path": "logs/clean.log",
                   "log_sha256": sha256_hex(clean.as_bytes()) },
    });
    logs.push(("logs/clean.log".to_string(), clean.as_bytes().to_vec()));
    let (outcome, strength) = if survivors > 0 {
        ("broken", None)
    } else if mutants == 0 {
        ("inconclusive", None)
    } else {
        ("holds", Some("reviewed"))
    };
    draft("review", claim, at, outcome, strength, body, logs)
}

/// A session statement for `session`, issued by `ledger`, as the ledger's
/// login writes it. Built from JSON so a test on older code compiles.
pub fn session_statement(
    ledger: &SigningKey,
    session: &SigningKey,
    id: &str,
) -> vibecheck_core::session::Statement {
    let pk = public_b64(session);
    let lpk = public_b64(ledger);
    let mut v = json!({
        "schema": vibecheck_core::session::SESSION_SCHEMA, "session_id": id, "public_key": pk,
        "key_id": key_hex(session), "team": "acme", "account": id, "kind": "agent",
        "issued_at": "2026-11-28T00:00:00.000Z", "expires_at": "2026-11-29T00:00:00.000Z",
        "ledger_id": key_hex(ledger),
        "signature": {"alg": "ed25519", "key_id": key_hex(ledger), "public_key": lpk, "sig": ""},
    });
    let sig = sign(ledger, &signing_bytes(&v).unwrap());
    v["signature"]["sig"] = json!(sig);
    serde_json::from_value(v).unwrap()
}

/// The author's run bundle for `at`, signed by its own producer key and by
/// the author's session.
pub fn session_bundle(at: &At, ledger: &SigningKey, author: &SigningKey) -> Vec<u8> {
    let signer = key(203);
    let files = run_bundle(&at.commit, &at.tree, &[], &signer);
    let (_, bytes) = files
        .into_iter()
        .find(|(p, _)| p.ends_with("attestation.json"))
        .unwrap();
    let mut v: Value = serde_json::from_slice(&bytes).unwrap();
    let st = session_statement(ledger, author, "author-session");
    vibecheck_core::session::attach(&mut v, Some(&(st, author.clone()))).unwrap();
    let sig = sign(&signer, &signing_bytes(&v).unwrap());
    v["signature"]["sig"] = json!(sig);
    let mut out = canonical_bytes(&v).unwrap();
    out.push(b'\n');
    out
}

/// A review as `review_draft` makes it, but with the sessions verified: it
/// carries the author's run bundle, signed by one session `ledger` issued,
/// and is itself signed by another. Call `sign_producer` once, last, and
/// pin `ledger` when checking it.
pub fn verified_review(
    claim: &Defined,
    at: &At,
    mutants: usize,
    survivors: usize,
    ledger: &SigningKey,
) -> Draft {
    with_verified_sessions(review_draft(claim, at, mutants, survivors), at, ledger)
}

/// Adds the author's bundle and both sessions to a review draft. The
/// session signature covers the body, so edit the draft before this.
pub fn with_verified_sessions(mut d: Draft, at: &At, ledger: &SigningKey) -> Draft {
    let bundle = session_bundle(at, ledger, &key(201));
    let path = "logs/author-bundle.json";
    d.value["logs"]
        .as_array_mut()
        .unwrap()
        .push(json!({"path": path, "sha256": sha256_hex(&bundle)}));
    d.logs.insert(path.into(), bundle.clone());
    d.value["body"]["author_bundle"] = json!({"log_path": path, "log_sha256": sha256_hex(&bundle)});
    d.value["body"]["author_session"] = json!("author-session");
    d.value["body"]["reviewer_session"] = json!("reviewer-session");
    for line in [
        vibecheck_core::session::NOT_PROVEN_PEOPLE,
        vibecheck_core::session::NOT_PROVEN_WINDOW,
    ] {
        d.value["not_proven"]
            .as_array_mut()
            .unwrap()
            .push(json!(line));
    }
    let reviewer = key(202);
    let st = session_statement(ledger, &reviewer, "reviewer-session");
    vibecheck_core::session::attach(&mut d.value, Some(&(st, reviewer))).unwrap();
    d
}

/// Old and new code compared on `inputs` cases; each difference is
/// `(category, declared)` as the comparing tool marked it.
pub fn comparison_draft(
    claim: &Defined,
    at: &At,
    inputs: u64,
    differences: &[(&str, bool)],
) -> Draft {
    let list: Vec<Value> = differences
        .iter()
        .enumerate()
        .map(|(i, (category, declared))| {
            json!({"input_sha256": sha256_hex(format!("{i}").as_bytes()), "category": category, "declared": declared})
        })
        .collect();
    let body = json!({"inputs": inputs, "called": ["f"], "differences": list});
    let undeclared = differences.iter().any(|(_, d)| !d);
    let (outcome, strength) = if undeclared {
        ("broken", None)
    } else if inputs >= 100 {
        ("holds", Some("shown_broadly"))
    } else {
        ("inconclusive", None)
    };
    let mut d = draft("comparison", claim, at, outcome, strength, body, vec![]);
    d.value["not_proven"]
        .as_array_mut()
        .unwrap()
        .push(json!(crate::evidence::NP_CALLED));
    d
}

pub fn bytes(value: &Value) -> Vec<u8> {
    let mut b = canonical_bytes(value).unwrap();
    b.push(b'\n');
    b
}

/// The record's directory name: SHA-256 of its file bytes.
pub fn record_sha(value: &Value) -> String {
    sha256_hex(&bytes(value))
}

/// Signs as producer, replacing any signature, and drops any receipt.
pub fn sign_producer(d: &mut Draft, producer: &SigningKey) {
    sign_envelope(&mut d.value, producer);
    d.receipt = None;
}

pub const RERUN: &[&str] = &[
    "canonical_form",
    "producer_signature",
    "outcome_recomputed",
    "logs_hashed",
    "re_ran",
];
pub const COUNTERSIGNED: &[&str] = &[
    "canonical_form",
    "producer_signature",
    "outcome_recomputed",
    "logs_hashed",
];

/// A receipt from `ledger` for the record's current bytes: a one-entry
/// RFC 6962 log, whose root is the entry's leaf hash.
pub fn countersign(d: &mut Draft, ledger: &SigningKey, checked: &[&str]) {
    let doc = bytes(&d.value);
    let not_checked: Vec<&str> = WORDS
        .iter()
        .copied()
        .filter(|w| !checked.contains(w))
        .collect();
    let mut entry = json!({
        "schema": ENTRY_SCHEMA,
        "document_sha256": sha256_hex(&doc),
        "document_schema": d.value["schema"],
        "producer_key_id": d.value["signature"]["key_id"],
        "submitter": "sim",
        "received_at": "2026-11-28T20:00:01Z",
        "subject": {
            "repo": d.value["subject"]["repo"],
            "commit": d.value["subject"]["commit"],
            "tree_hash": d.value["subject"]["tree_hash"],
        },
        "ledger_checked": checked,
        "not_checked": not_checked,
    });
    // A receipt says re_ran only with the ledger's record of a re-run that agreed.
    if checked.contains(&"re_ran") {
        entry["schema"] = RERUN_ENTRY_SCHEMA.into();
        entry["rerun"] = json!({
            "of_entry": 0, "outcome": "agrees", "reason": "sim", "steps": [],
            "differences": [], "not_rerun": [], "validate": null,
            "worker_key_id": null, "worker_bundle_sha256": null, "vibecheck_sha256": null,
            "started_at": "2026-11-28T20:00:01Z", "finished_at": "2026-11-28T20:00:01Z",
        });
    }
    let mut leaf = vec![0u8];
    leaf.extend(canonical_bytes(&entry).unwrap());
    let mut head = json!({
        "schema": TREE_HEAD_SCHEMA, "ledger_id": key_hex(ledger), "size": 1,
        "root": sha256_hex(&leaf), "issued_at": "2026-11-28T20:00:01Z",
    });
    sign_envelope(&mut head, ledger);
    let mut receipt = json!({
        "schema": RECEIPT_SCHEMA,
        "entry": entry,
        "inclusion_proof": {"leaf_index": 0, "tree_size": 1, "hashes": []},
        "tree_head": head,
    });
    sign_envelope(&mut receipt, ledger);
    d.receipt = Some(bytes(&receipt));
}

pub fn raw(d: &Draft) -> RawRecord {
    RawRecord {
        origin: "testkit".into(),
        bytes: bytes(&d.value),
        logs: d.logs.clone(),
        receipt: d.receipt.clone(),
    }
}

/// The files a record is committed as: `(path, bytes)`.
pub fn repo_files(d: &Draft) -> Vec<(String, Vec<u8>)> {
    let dir = format!(
        "{EVIDENCE_DIR}/{}/{}",
        d.value["claim"]["id"].as_str().unwrap(),
        record_sha(&d.value)
    );
    let mut out = vec![(format!("{dir}/{RECORD_FILE}"), bytes(&d.value))];
    for (p, b) in &d.logs {
        out.push((format!("{dir}/{p}"), b.clone()));
    }
    if let Some(r) = &d.receipt {
        out.push((format!("{dir}/{RECEIPT_FILE}"), r.clone()));
    }
    out
}

pub fn sign_policy(policy: &[u8], owner: &SigningKey) -> String {
    sign(owner, &policy_message(policy))
}

pub fn approval(items: &[String], owner: &SigningKey) -> Vec<u8> {
    let mut v = json!({
        "schema": APPROVAL_SCHEMA,
        "items": items,
        "note": "approved",
        "signature": {"alg": "ed25519", "key_id": key_hex(owner), "sig": ""},
    });
    v["signature"]["sig"] = json!(sign(owner, &approval_message(&v).unwrap()));
    serde_json::to_vec(&v).unwrap()
}

/// A signed, passing run bundle for `tree` and its logs, as the files to
/// commit under `.vibecheck/out/run/`. Each `(id, touched)` is a kept claim
/// whose test passed; `touched` lists the files the change touched that it
/// depends on, so a non-empty list makes it hold for old cases only.
#[allow(clippy::too_many_lines)]
pub fn run_bundle(
    commit: &str,
    tree: &str,
    kept: &[(&str, &[&str])],
    signer: &SigningKey,
) -> Vec<(String, Vec<u8>)> {
    use vibecheck_core::bundle::{
        compute_verdict, file_bytes, Attestation, ClaimsRecord, KeptRecord, SCHEMA as BUNDLE_SCHEMA,
    };
    let dir = ".vibecheck/out/run";
    let log = b"ok\n".to_vec();
    let mut files = vec![(format!("{dir}/logs/ok.log"), log.clone())];
    let kept: Vec<KeptRecord> = kept
        .iter()
        .map(|(id, touched)| {
            let mut after = step(id, "true", 0, &log);
            after.log_path = vibecheck_core::claims::after_log_path(id);
            // Built from JSON, so a field the bundle adds later, which old
            // bundles leave out, needs no edit here.
            let v = json!({
                "id": id,
                "claim_sha256": "a".repeat(64),
                "deps_sha256": "b".repeat(64),
                "says": "x",
                "added": false,
                "changes": [],
                "after": after,
                "touched_count": touched.len() as u64,
                "touched": touched,
            });
            serde_json::from_value::<KeptRecord>(v).unwrap_or_else(|e| panic!("kept record: {e}"))
        })
        .collect();
    let mut claims = ClaimsRecord {
        set_up: true,
        file_sha256: Some("c".repeat(64)),
        base_file_sha256: Some("c".repeat(64)),
        reason: Some("kept claims only".into()),
        base_setup: Vec::new(),
        base_unchanged: true,
        new: Vec::new(),
        kept,
        removed: Vec::new(),
        untested: Vec::new(),
        evidence: None,
    };
    let checks = vec![step("ok", "true", 0, &log)];
    let (result, evidence) = compute_verdict(&[], &checks, true, Some(&claims));
    claims.evidence = evidence;
    // Built from JSON, so a field the bundle adds later, which old bundles
    // leave out, needs no edit here.
    let v = json!({
        "schema": BUNDLE_SCHEMA,
        "subject": {
            "repo": "",
            "head_commit": commit,
            "tree_hash": tree,
            "base_commit": commit,
        },
        "change": {
            "files_changed": 0,
            "insertions": 0,
            "deletions": 0,
            "paths": [],
            "config_changed": false,
        },
        "environment": {
            "clean_worktree": true,
            "dirty": false,
            "platform": "test",
            "vibecheck_version": "0",
            "env_passed": [],
            "caches_shared": [],
            "config_sha256": "d".repeat(64),
        },
        "agent": { "session": null },
        "setup": [],
        "checks": checks,
        "claims": claims,
        "result": result,
        "started_at": "2026-11-28T00:00:00Z",
        "finished_at": "2026-11-28T00:00:01Z",
        "signature": {
            "alg": "ed25519",
            "key_id": key_hex(signer),
            "public_key": public_b64(signer),
            "sig": "",
        },
    });
    let mut b = serde_json::from_value::<Attestation>(v).unwrap_or_else(|e| panic!("bundle: {e}"));
    let value = serde_json::to_value(&b).unwrap();
    b.signature.sig = sign(signer, &signing_bytes(&value).unwrap());
    files.push((format!("{dir}/attestation.json"), file_bytes(&b).unwrap()));
    files
}
