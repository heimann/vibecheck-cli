//! `evidence::check_signed`, what the ledger accepts before a record's logs
//! arrive: the same form and signature steps as `check`, and nothing more.
#![allow(clippy::unwrap_used)]

use std::collections::BTreeMap;

use serde_json::Value;
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::evidence::{check, check_signed, RawRecord};
use vibecheck_core::keys::{encode_public_key, key_id, sign, signing_key_from_seed};

const RECORD: &[u8] = include_bytes!("../testdata/evidence/record.json");
const BEFORE: &[u8] = include_bytes!("../testdata/evidence/logs/before.log");
const AFTER: &[u8] = include_bytes!("../testdata/evidence/logs/after.log");
const ALL: [(&str, &[u8]); 2] = [("logs/before.log", BEFORE), ("logs/after.log", AFTER)];

fn raw(logs: &[(&str, &[u8])]) -> RawRecord {
    RawRecord {
        origin: "test".into(),
        bytes: RECORD.to_vec(),
        logs: logs
            .iter()
            .map(|(p, b)| (p.to_string(), b.to_vec()))
            .collect::<BTreeMap<_, _>>(),
        receipt: None,
    }
}

#[test]
fn a_signed_record_without_its_logs_is_signed_but_not_recomputed() {
    let s = check_signed(RECORD).unwrap();
    assert_eq!(
        (s.kind.as_str(), s.claim_id.as_str()),
        ("test", "evidence-add-checks-before-storing")
    );
    assert_eq!(s.logs.len(), 2);
    // Without the log the full check, the only one that recomputes, refuses.
    assert!(check(&raw(&[]), &[]).unwrap_err().contains("missing"));
    assert!(check(&raw(&ALL[1..]), &[]).unwrap_err().contains("missing"));
    assert!(check(&raw(&ALL), &[]).is_ok());
}

#[test]
fn an_edited_record_fails_both_checks_the_same_way() {
    let text = std::str::from_utf8(RECORD).unwrap();
    let edited = text.replacen(
        "evidence-add-checks-before-storing",
        "evidence-add-checks-before-storin",
        1,
    );
    let e = check_signed(edited.as_bytes()).unwrap_err();
    let mut r = raw(&ALL);
    r.bytes = edited.into_bytes();
    assert_eq!(check(&r, &[]).unwrap_err(), e);
}

/// The fixture, with `edit` applied, signed again by another producer.
fn resigned(edit: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Vec<u8> {
    let mut v: Value = serde_json::from_slice(RECORD).unwrap();
    let o = v.as_object_mut().unwrap();
    edit(o);
    let key = signing_key_from_seed([7; 32]);
    let public = key.verifying_key();
    o.insert(
        "signature".into(),
        serde_json::json!({"alg": "ed25519", "key_id": key_id(&public),
            "public_key": encode_public_key(&public).trim_end(), "sig": ""}),
    );
    let sig = sign(&key, &signing_bytes(&v).unwrap());
    v["signature"]["sig"] = Value::String(sig);
    let mut bytes = canonical_bytes(&v).unwrap();
    bytes.push(b'\n');
    bytes
}

#[test]
fn a_bad_session_block_is_refused_before_the_logs_arrive() {
    // Control: re-signing alone keeps it acceptable.
    assert!(check_signed(&resigned(|_| {})).is_ok());
    let bad = resigned(|o| {
        o.insert(
            "session".into(),
            // Well formed, so it gets past reading the record, but not a session statement.
            serde_json::json!({"sig": "s", "statement": {
                "schema": "vibecheck/not-a-session/v0", "session_id": "s1", "public_key": "p",
                "key_id": "k", "team": "t", "account": null, "kind": "agent",
                "issued_at": "2026-11-29T00:00:00Z", "expires_at": "2026-11-30T00:00:00Z",
                "ledger_id": "l",
                "signature": {"alg": "ed25519", "key_id": "k", "public_key": "p", "sig": "s"}}}),
        );
    });
    let e = check_signed(&bad).unwrap_err();
    assert!(e.contains("session.statement.schema"), "{e}");
    let mut r = raw(&ALL);
    r.bytes = bad;
    assert_eq!(check(&r, &[]).unwrap_err(), e);
}
