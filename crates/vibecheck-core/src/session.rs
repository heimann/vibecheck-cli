//! Sessions: which signed-in agent session made a document, checkable
//! offline.
//!
//! At login the CLI makes a fresh ed25519 session key and sends only its
//! public key. The ledger answers with a `vibecheck/session/v0` statement it
//! signs with its own key: the session's id, public key, team, account and
//! kind, and when it was issued and expires. A document made while signed in
//! (an attestation bundle or an evidence record) carries
//! `session: {statement, sig}`, where `sig` is the session key's signature
//! over the canonical JSON of the document without `signature` and without
//! `session.sig`. The producer's `signature` then covers everything but
//! itself, the session block included. The session key is never the
//! producer key.
//!
//! Whether two documents come from different sessions is decided only from
//! verified statements: both statements signed by a pinned ledger key, each
//! document's session signature good under its statement's key. Anything
//! missing or unverifiable counts as the same session (fail closed).

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(test)]
use crate::bundle::SIGNATURE_ALG;
use crate::bundle::{canonical_bytes, Signature};
use crate::keys::{decode_public_key, encode_public_key, key_id, sign, verify, TrustedKey};

pub const SESSION_SCHEMA: &str = "vibecheck/session/v0";

/// Always in what a document with a session does not prove: its time is the
/// producer's own word. A ledger receipt received inside the session's window
/// shows it instead (`received_in_window`).
pub const NOT_PROVEN_WINDOW: &str = "that the record was made while its session was valid";
/// Always true of two different sessions.
pub const NOT_PROVEN_PEOPLE: &str =
    "that different sessions are different people or different machines, or that one session never saw the other's context";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Statement {
    pub schema: String,
    pub session_id: String,
    /// Base64 of the session's 32-byte ed25519 public key.
    pub public_key: String,
    pub key_id: String,
    pub team: String,
    /// A GitHub login, or `actions:<repo>@<ref>`, or null for a team token.
    pub account: Option<String>,
    /// `person`, `agent` or `team`: the token the session came with.
    pub kind: String,
    pub issued_at: String,
    pub expires_at: String,
    /// The key id of the ledger that issued it.
    pub ledger_id: String,
    pub signature: Signature,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Block {
    pub statement: Statement,
    pub sig: String,
}

/// A session block whose signatures check out, under a pinned ledger key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub session_id: String,
    pub team: String,
    pub account: Option<String>,
    pub kind: String,
    pub issued_at: String,
    pub expires_at: String,
}

/// The bytes the session signature covers.
fn block_message(doc: &Value) -> Result<Vec<u8>, String> {
    let mut v = doc.clone();
    let o = v
        .as_object_mut()
        .ok_or("the document is not a JSON object")?;
    o.remove("signature");
    let session = o
        .get_mut("session")
        .and_then(Value::as_object_mut)
        .ok_or("the document has no session block")?;
    session.remove("sig");
    canonical_bytes(&v)
}

/// The session block for `doc` (which has no `session` yet and whose
/// `signature` is not final), signed with `key`. Put it in the document as
/// `session`, then sign the document with the producer key.
pub fn sign_block(doc: &Value, statement: &Statement, key: &SigningKey) -> Result<Block, String> {
    if encode_public_key(&key.verifying_key()).trim_end() != statement.public_key {
        return Err("the session key is not the one the statement names".into());
    }
    let mut v = doc.clone();
    let o = v
        .as_object_mut()
        .ok_or("the document is not a JSON object")?;
    let st = serde_json::to_value(statement).map_err(|e| e.to_string())?;
    o.insert("session".into(), serde_json::json!({ "statement": st }));
    Ok(Block {
        statement: statement.clone(),
        sig: sign(key, &block_message(&v)?),
    })
}

/// A signed-in session: the ledger's statement and the session's own key.
pub type SignedIn = (Statement, SigningKey);

/// Adds the session block to `doc` (signed last by the producer, after
/// this). `None` leaves it as it is.
pub fn attach(doc: &mut Value, session: Option<&SignedIn>) -> Result<(), String> {
    let Some((statement, key)) = session else {
        return Ok(());
    };
    let block = sign_block(doc, statement, key)?;
    let o = doc
        .as_object_mut()
        .ok_or("the document is not a JSON object")?;
    o.insert(
        "session".into(),
        serde_json::to_value(block).map_err(|e| e.to_string())?,
    );
    Ok(())
}

/// Checks a document's session block without trusting any ledger: the
/// statement's shape and its own signature, the key id, the session
/// signature over the document, and that the session key is not the producer
/// key. `Ok(None)` when there is no block. Every reader of a document with a
/// block runs this; a block that fails it makes the document invalid.
pub fn check_block(doc: &Value, producer_key_id: &str) -> Result<Option<Block>, String> {
    let Some(raw) = doc.get("session") else {
        return Ok(None);
    };
    let block: Block = serde_json::from_value(raw.clone())
        .map_err(|e| format!("session does not match its schema: {e}"))?;
    let s = &block.statement;
    if s.schema != SESSION_SCHEMA {
        return Err(format!(
            "session.statement.schema is not {SESSION_SCHEMA:?}"
        ));
    }
    let key = decode_public_key(&s.public_key).map_err(|e| format!("session public key: {e}"))?;
    if key_id(&key.key) != s.key_id || encode_public_key(&key.key).trim_end() != s.public_key {
        return Err("session.statement.key_id is not the SHA-256 of its public key".into());
    }
    if s.key_id == producer_key_id {
        return Err("the session key is the producer key; it must be its own key".into());
    }
    if !time_ok(&s.issued_at) || !time_ok(&s.expires_at) || s.issued_at >= s.expires_at {
        return Err("session.statement times are not an RFC 3339 UTC window".into());
    }
    let statement = serde_json::to_value(s).map_err(|e| e.to_string())?;
    let ledger = crate::receipt::check_signed(&statement, "session.statement")?;
    if ledger.key_id != s.ledger_id {
        return Err("session.statement.ledger_id is not the key that signed it".into());
    }
    verify(&key.key, &block_message(doc)?, &block.sig)
        .map_err(|_| "the session signature does not match the document".to_string())?;
    Ok(Some(block))
}

/// The document's session, when its block checks out and the ledger that
/// issued it is pinned. Otherwise `None`: nothing is known about the session.
pub fn verified(doc: &Value, producer_key_id: &str, pinned: &[TrustedKey]) -> Option<Verified> {
    let block = check_block(doc, producer_key_id).ok()??;
    let s = block.statement;
    if !pinned.iter().any(|k| k.key_id == s.ledger_id) {
        return None;
    }
    Some(Verified {
        session_id: s.session_id,
        team: s.team,
        account: s.account,
        kind: s.kind,
        issued_at: s.issued_at,
        expires_at: s.expires_at,
    })
}

/// Fail closed: two documents count as from different sessions only when both
/// sessions are verified and their ids differ.
pub fn same_session(a: Option<&Verified>, b: Option<&Verified>) -> bool {
    !matches!((a, b), (Some(a), Some(b)) if a.session_id != b.session_id)
}

/// A separate, stronger fact than different sessions, never a strength:
/// both sessions verified and named for different accounts.
pub fn different_accounts(a: Option<&Verified>, b: Option<&Verified>) -> bool {
    matches!((a, b), (Some(a), Some(b))
        if !same_session(Some(a), Some(b)) && a.account.is_some() && b.account.is_some() && a.account != b.account)
}

/// True when a ledger received the document (`received_at` of a pinned
/// receipt) while its session was valid; then `NOT_PROVEN_WINDOW` no longer
/// applies to it.
pub fn received_in_window(received_at: &str, v: &Verified) -> bool {
    time_ok(received_at)
        && v.issued_at.as_str() <= received_at
        && received_at < v.expires_at.as_str()
}

/// `YYYY-MM-DDTHH:MM:SS.mmmZ`, the ledger's format, so times compare as text.
fn time_ok(t: &str) -> bool {
    let b = t.as_bytes();
    b.len() == 24
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            19 => *c == b'.',
            23 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundle::signing_bytes;
    use crate::keys::{decode_public_key, signing_key_from_seed};
    use serde_json::json;

    const ISSUED: &str = "2026-11-29T10:00:00.000Z";
    const EXPIRES: &str = "2026-11-29T22:00:00.000Z";

    fn pinned(k: &SigningKey) -> TrustedKey {
        decode_public_key(&encode_public_key(&k.verifying_key())).unwrap()
    }

    fn statement(ledger: &SigningKey, session: &SigningKey, id: &str, account: &str) -> Statement {
        let pk = encode_public_key(&session.verifying_key())
            .trim_end()
            .to_string();
        let lpk = encode_public_key(&ledger.verifying_key())
            .trim_end()
            .to_string();
        let mut v = json!({
            "schema": SESSION_SCHEMA, "session_id": id, "public_key": pk,
            "key_id": key_id(&session.verifying_key()), "team": "acme",
            "account": account, "kind": "agent", "issued_at": ISSUED,
            "expires_at": EXPIRES, "ledger_id": key_id(&ledger.verifying_key()),
            "signature": {"alg": SIGNATURE_ALG, "key_id": key_id(&ledger.verifying_key()),
                          "public_key": lpk, "sig": ""}
        });
        let sig = sign(ledger, &signing_bytes(&v).unwrap());
        v["signature"]["sig"] = json!(sig);
        serde_json::from_value(v).unwrap()
    }

    /// A document signed the way producers do: session first, producer last.
    fn doc(st: &Statement, session: &SigningKey, producer: &SigningKey, body: &str) -> Value {
        let mut d = json!({"schema": "x", "body": body,
            "signature": {"alg": SIGNATURE_ALG, "key_id": key_id(&producer.verifying_key()),
                          "public_key": "", "sig": ""}});
        let b = sign_block(&d, st, session).unwrap();
        d["session"] = serde_json::to_value(b).unwrap();
        let sig = sign(producer, &signing_bytes(&d).unwrap());
        d["signature"]["sig"] = json!(sig);
        d
    }

    struct World {
        ledger: SigningKey,
        producer: SigningKey,
        s1: SigningKey,
        s2: SigningKey,
    }

    fn world() -> World {
        World {
            ledger: signing_key_from_seed([1; 32]),
            producer: signing_key_from_seed([2; 32]),
            s1: signing_key_from_seed([3; 32]),
            s2: signing_key_from_seed([4; 32]),
        }
    }

    fn pid(w: &World) -> String {
        key_id(&w.producer.verifying_key())
    }

    #[test]
    fn two_verified_sessions_differ_and_one_session_twice_does_not() {
        let w = world();
        let a = doc(
            &statement(&w.ledger, &w.s1, "s_01", "alice"),
            &w.s1,
            &w.producer,
            "a",
        );
        let b = doc(
            &statement(&w.ledger, &w.s2, "s_02", "bob"),
            &w.s2,
            &w.producer,
            "b",
        );
        let c = doc(
            &statement(&w.ledger, &w.s1, "s_01", "alice"),
            &w.s1,
            &w.producer,
            "c",
        );
        let pins = [pinned(&w.ledger)];
        let (va, vb, vc) = (
            verified(&a, &pid(&w), &pins),
            verified(&b, &pid(&w), &pins),
            verified(&c, &pid(&w), &pins),
        );
        assert!(va.is_some() && vb.is_some());
        assert!(!same_session(va.as_ref(), vb.as_ref()));
        assert!(different_accounts(va.as_ref(), vb.as_ref()));
        assert!(same_session(va.as_ref(), vc.as_ref()));
        assert!(!different_accounts(va.as_ref(), vc.as_ref()));
    }

    #[test]
    fn missing_or_unpinned_sessions_count_as_the_same() {
        let w = world();
        let a = doc(
            &statement(&w.ledger, &w.s1, "s_01", "alice"),
            &w.s1,
            &w.producer,
            "a",
        );
        let b = doc(
            &statement(&w.ledger, &w.s2, "s_02", "bob"),
            &w.s2,
            &w.producer,
            "b",
        );
        let pins = [pinned(&w.ledger)];
        let va = verified(&a, &pid(&w), &pins);
        assert!(same_session(va.as_ref(), None));
        assert!(same_session(None, None));
        // A ledger the reader has not pinned vouches for nothing.
        let other = [pinned(&signing_key_from_seed([9; 32]))];
        assert_eq!(verified(&b, &pid(&w), &other), None);
        assert!(same_session(
            va.as_ref(),
            verified(&b, &pid(&w), &other).as_ref()
        ));
        // So does a statement an agent signed itself, even with the ledger's id.
        let forged = doc(
            &statement(&w.s2, &w.s2, "s_02", "bob"),
            &w.s2,
            &w.producer,
            "b",
        );
        assert_eq!(verified(&forged, &pid(&w), &pins), None);
    }

    #[test]
    fn a_block_moved_to_another_document_or_edited_fails() {
        let w = world();
        let a = doc(
            &statement(&w.ledger, &w.s1, "s_01", "alice"),
            &w.s1,
            &w.producer,
            "a",
        );
        let mut moved = a.clone();
        moved["body"] = json!("something else");
        assert!(check_block(&moved, &pid(&w)).is_err());
        let mut renamed = a.clone();
        renamed["session"]["statement"]["session_id"] = json!("s_99");
        assert!(check_block(&renamed, &pid(&w)).is_err());
        let mut extra = a.clone();
        extra["session"]["note"] = json!("hi");
        assert!(check_block(&extra, &pid(&w)).is_err());
        // The producer may re-sign freely; the session signature does not cover it.
        let mut resigned = a;
        resigned["signature"]["sig"] = json!("x");
        assert!(check_block(&resigned, &pid(&w)).is_ok());
    }

    #[test]
    fn the_session_key_may_not_be_the_producer_key() {
        let w = world();
        let st = statement(&w.ledger, &w.producer, "s_01", "alice");
        let d = doc(&st, &w.producer, &w.producer, "a");
        let err = check_block(&d, &pid(&w)).unwrap_err();
        assert!(err.contains("producer key"), "{err}");
    }

    #[test]
    fn a_wrong_key_cannot_sign_for_a_statement() {
        let w = world();
        let st = statement(&w.ledger, &w.s1, "s_01", "alice");
        assert!(sign_block(&json!({"a": 1}), &st, &w.s2).is_err());
    }

    #[test]
    fn received_at_must_fall_inside_the_window() {
        let w = world();
        let a = doc(
            &statement(&w.ledger, &w.s1, "s_01", "alice"),
            &w.s1,
            &w.producer,
            "a",
        );
        let v = verified(&a, &pid(&w), &[pinned(&w.ledger)]).unwrap();
        assert!(received_in_window(ISSUED, &v));
        assert!(received_in_window("2026-11-29T21:59:59.999Z", &v));
        assert!(!received_in_window(EXPIRES, &v));
        assert!(!received_in_window("2026-11-29T09:59:59.999Z", &v));
        assert!(!received_in_window("2026-11-29T12:00:00Z", &v));
    }
}
