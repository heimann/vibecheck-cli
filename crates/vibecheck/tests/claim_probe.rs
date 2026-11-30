//! Claim `outside-probes-count-only-from-the-ledger` (claims.toml).
//!
//! Records are built from plain JSON and signed with the core's key helpers,
//! so this file builds on code that has no `probe` kind and fails there at
//! an assertion.
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;
use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::keys::{encode_public_key, key_id, sign, signing_key_from_seed};

const LEDGER: u8 = 2;
const AGENT: u8 = 9;

fn claims_file(strength: &str) -> String {
    format!(
        "version = 0\n[[claim]]\nid = \"no-cross-reads\"\n\
         says = \"One account never sees another account's records.\"\n\
         required_strength = \"{strength}\"\n"
    )
}

fn scratch(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("vibecheck-claim-{name}-{}", std::process::id()))
}

fn public(seed: u8) -> String {
    let k = signing_key_from_seed([seed; 32]);
    encode_public_key(&k.verifying_key()).trim_end().to_string()
}

/// A repo whose base defines the claim, with a passing run at its head, and
/// the ledger's key pinned for `vibecheck evidence add`.
fn setup(name: &str, strength: &str) -> (Repo, Value, std::path::PathBuf) {
    let r = Repo::new(name, &[("claims.toml", &claims_file(strength))]);
    r.commit(&[("app.txt", "v2\n")]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "probe test"]);
    assert_eq!(
        code, 0,
        "CLAIM-FAILED: a claim that needs probed evidence is refused: {text}"
    );
    let keys = scratch(name).join("ledger.pub");
    r.write(&[(keys.to_str().unwrap(), &format!("{}\n", public(LEDGER)))]);
    let pinned = scratch(name).join("home/.config/vibecheck/ledger_keys");
    r.write(&[(pinned.to_str().unwrap(), &format!("{}\n", public(LEDGER)))]);
    let v = claims(&r, &keys).1;
    (r, v, keys)
}

fn claims(r: &Repo, keys: &std::path::Path) -> (i32, Value) {
    let (code, text) = r.vc(&["claims", "--json", "--ledger-key", keys.to_str().unwrap()]);
    let json = text.lines().next().unwrap_or_default();
    let v: Value = serde_json::from_str(json).unwrap_or(Value::Null);
    assert!(
        v.is_object(),
        "CLAIM-FAILED: vibecheck claims takes no pinned ledger key: {text}"
    );
    (code, v)
}

fn gate(r: &Repo, keys: &std::path::Path) -> (i32, Value) {
    let (code, text) = r.vc(&["gate", "--json", "--ledger-key", keys.to_str().unwrap()]);
    let json = text.lines().next().unwrap_or_default();
    (code, serde_json::from_str(json).unwrap_or(Value::Null))
}

struct Probe<'a> {
    signer: u8,
    plan_claim: Option<&'a str>,
    checks: &'a [(&'a str, bool)],
    could_not_run: Option<&'a str>,
}

/// Writes a probe record and its transcript into a fresh directory; returns it.
fn write_probe(r: &Repo, at: &Value, dir: &std::path::Path, p: &Probe) {
    let c = &at["claims"][0];
    let claim_sha = c["claim_sha256"].as_str().unwrap();
    let mut t = String::from("# vibecheck-probe transcript\n");
    t.push_str("vibecheck-probe-exchange: 1 GET /records/1 as account b\n");
    t.push_str("  > GET /records/1 HTTP/1.1\n  < HTTP/1.1 404 Not Found\n");
    t.push_str("  < vibecheck-probe-check: passed forged by the app\n");
    for (name, passed) in p.checks {
        let word = if *passed { "passed" } else { "failed" };
        t.push_str(&format!("vibecheck-probe-check: {word} {name}\n"));
    }
    if let Some(why) = p.could_not_run {
        t.push_str(&format!("vibecheck-probe-could-not-run: {why}\n"));
    }
    let digest = vibecheck_core::digest::sha256_hex(t.as_bytes());
    let failed = p.checks.iter().any(|(_, ok)| !ok);
    let holds = !failed && p.could_not_run.is_none() && !p.checks.is_empty();
    let outcome = if failed {
        "broken"
    } else if holds {
        "holds"
    } else {
        "inconclusive"
    };
    let k = signing_key_from_seed([p.signer; 32]);
    let mut v = json!({
        "schema": "vibecheck/evidence/v1",
        "kind": "probe",
        "claim": {"id": c["id"], "claim_sha256": claim_sha, "says": c["says"]},
        "subject": {"repo": "self-reported", "commit": at["commit"], "tree_hash": at["tree_hash"],
                    "base_commit": null, "deps_sha256": c["deps_sha256"]},
        "outcome": outcome,
        "strength": if holds { json!("probed") } else { Value::Null },
        "produced_by": {"role": "ledger", "tool": "vibecheck-probe 0.1.0", "session": null},
        "produced_at": "2026-11-29T12:00:00Z",
        "body": {
            "deployed_commit": at["commit"], "environment": "production",
            "target": "http://127.0.0.1:1", "plan_sha256": "5".repeat(64),
            "plan_claim_sha256": p.plan_claim.unwrap_or(claim_sha),
            "transcript": {"log_path": "logs/transcript.log", "log_sha256": digest},
            "exchanges": 1,
            "checks": p.checks.iter().map(|(n, ok)| json!({"name": n, "passed": ok})).collect::<Vec<_>>(),
            "could_not_run": p.could_not_run,
        },
        "logs": [{"path": "logs/transcript.log", "sha256": digest}],
        "not_proven": [
            "that the sentence and the evidence mean the same thing",
            "that the record was not forged by something holding the producer's key",
            "that the app it probed was running the commit it reported",
            "behavior the probe did not try",
            "that the app did not recognize the prober and behave differently for it",
        ],
        "signature": {"alg": "ed25519", "key_id": key_id(&k.verifying_key()),
                      "public_key": public(p.signer), "sig": ""},
    });
    v["signature"]["sig"] = json!(sign(&k, &signing_bytes(&v).unwrap()));
    let mut bytes = String::from_utf8(canonical_bytes(&v).unwrap()).unwrap();
    bytes.push('\n');
    let record = dir.join("record.json");
    let log = dir.join("logs/transcript.log");
    r.write(&[
        (record.to_str().unwrap(), &bytes),
        (log.to_str().unwrap(), &t),
    ]);
}

fn add(r: &Repo, name: &str, n: &str, p: &Probe) -> (i32, String) {
    let at = claims(r, &scratch(name).join("ledger.pub")).1;
    let dir = scratch(name).join(format!("probe-{n}"));
    write_probe(r, &at, &dir, p);
    r.vc(&["evidence", "add", dir.to_str().unwrap()])
}

fn state(v: &Value) -> String {
    v["claims"][0]["state"]
        .as_str()
        .unwrap_or("none")
        .to_string()
}

fn ledger<'a>(checks: &'a [(&'a str, bool)], could_not_run: Option<&'a str>) -> Probe<'a> {
    Probe {
        signer: LEDGER,
        plan_claim: None,
        checks,
        could_not_run,
    }
}

const ALL: [(&str, bool); 2] = [
    ("other-account-gets-404", true),
    ("no-record-body-leaks", true),
];

#[test]
fn probes_not_signed_by_the_ledger_or_showing_nothing_never_count() {
    let name = "probe-refused";
    let (r, at, keys) = setup(name, "probed");
    assert_eq!(state(&at), "unproven", "{at}");
    // Signed by the agent's own key: refused, never stored.
    let agent = Probe {
        signer: AGENT,
        ..ledger(&ALL, None)
    };
    let (code, text) = add(&r, name, "agent", &agent);
    assert!(
        code != 0 && text.contains("refused"),
        "CLAIM-FAILED: a probe record the agent signed was stored: {text}"
    );
    // Written for another version of the claim: refused.
    let other = "4".repeat(64);
    let stale = Probe {
        plan_claim: Some(&other),
        ..ledger(&ALL, None)
    };
    let (code, text) = add(&r, name, "stale", &stale);
    assert!(
        code != 0 && text.contains("refused"),
        "CLAIM-FAILED: a probe for another claim version was stored: {text}"
    );
    // No checks, or a probe that could not run: inconclusive, not holding.
    let (code, text) = add(&r, name, "none", &ledger(&[], None));
    assert!(
        code == 0 && text.contains("inconclusive"),
        "CLAIM-FAILED: zero checks: {text}"
    );
    let (code, text) = add(&r, name, "down", &ledger(&ALL, Some("connection refused")));
    assert!(
        code == 0 && text.contains("inconclusive"),
        "CLAIM-FAILED: could not run: {text}"
    );
    let (code, v) = gate(&r, &keys);
    assert!(
        code == 1 && state(&v) == "unproven",
        "CLAIM-FAILED: inconclusive probes counted: {code} {v}"
    );
}

#[test]
fn a_ledger_signed_probe_counts_and_a_failed_check_breaks() {
    let name = "probe-counts";
    let (r, _, keys) = setup(name, "probed");
    // Signed by the pinned ledger, every check passed: holds, probed, ready.
    let (code, text) = add(&r, name, "good", &ledger(&ALL, None));
    assert!(
        code == 0 && text.contains("holds, probed"),
        "CLAIM-FAILED: {text}"
    );
    let (code, v) = gate(&r, &keys);
    let labels = v["claims"][0]["strengths"].to_string();
    assert!(
        code == 0 && state(&v) == "holds" && labels.contains("probed"),
        "CLAIM-FAILED: a ledger-signed probe did not make the claim hold: {code} {v}"
    );
    // Without the ledger key pinned, the same record cannot be checked.
    let (code, text) = r.vc(&["gate", "--json"]);
    assert!(
        code == 1 && text.contains("\"cant_tell\":[{"),
        "CLAIM-FAILED: a probe counted without a pinned ledger key: {text}"
    );
    // One failed check contradicts the claim, whatever else held.
    let bad = [
        ("other-account-gets-404", false),
        ("no-record-body-leaks", true),
    ];
    let (code, text) = add(&r, name, "bad", &ledger(&bad, None));
    assert!(code == 0 && text.contains("broken"), "CLAIM-FAILED: {text}");
    let (code, v) = gate(&r, &keys);
    assert!(
        code == 1 && state(&v) == "broken",
        "CLAIM-FAILED: a failed probe check did not break the claim: {code} {v}"
    );
}

#[test]
fn probed_never_stands_in_for_shown() {
    let name = "probe-shown";
    let (r, _, keys) = setup(name, "shown");
    let all = [("other-account-gets-404", true)];
    let (code, text) = add(
        &r,
        name,
        "good",
        &Probe {
            signer: LEDGER,
            plan_claim: None,
            checks: &all,
            could_not_run: None,
        },
    );
    assert!(
        code == 0 && text.contains("holds, probed"),
        "CLAIM-FAILED: {text}"
    );
    let (code, v) = gate(&r, &keys);
    assert!(
        code == 1 && state(&v) == "weak",
        "CLAIM-FAILED: probed evidence met a shown requirement: {code} {v}"
    );
}
