//! Evidence records (`vibecheck/evidence/v1`, contract 1) for proofs, and
//! for plain tests run by `vibecheck-proof run` (strength `checked` only:
//! the old-code run that earns `shown` belongs to `vibecheck verify`).
//!
//! A record's outcome and strength are never trusted as written: every
//! reader recomputes them from the body and the stored log with
//! [`recompute`], and rejects a record whose stated values differ.

use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vibecheck_core::bundle::{canonical_bytes, StepRecord};
use vibecheck_core::digest::{is_git_oid, is_lower_hex, sha256_hex};
use vibecheck_core::keys::{decode_public_key, key_id, sign, verify};

use vibecheck_core::claims::Strength;
pub use vibecheck_core::evidence::{proof_verdict, Checker, FunctionResult, Input, ProofBody};

pub const SCHEMA: &str = "vibecheck/evidence/v1";
pub const RECORD_FILE: &str = "record.json";
pub const LOG_PATH: &str = "logs/after.log";
pub const MAX_RECORD_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_LOG_BYTES: usize = 64 * 1024 * 1024;

/// The contract's minimum `not_proven` lines for every proof and test record.
pub const NOT_PROVEN_ALL: &[&str] = &[
    "that the sentence and the evidence mean the same thing",
    "that the record was not forged by something holding the producer's key",
    "that the environment was hermetic",
];
/// And for proof records (contract 8), besides every `assumed` and
/// `unchecked` line.
pub const NOT_PROVEN_PROOF: &[&str] = &[
    "that this command checks a proof of the sentence",
    "that the pinned statement means the sentence (a person read it)",
    "that the proof checker, its solver and the compiler are correct",
];

/// What every Verus proof here takes on trust, whatever the claim.
pub const VERUS_TRUSTS: &[&str] = &[
    "that Verus, the Z3 solver it runs, and the Rust compiler are correct",
    "that vstd's specifications of Vec, integers and other std types match what std does (the Verus release checked vstd; this run did not re-check it)",
    "that memory, the allocator and the hardware work; running out of memory is not modelled and would abort",
    "that Rust's privacy rules keep code outside the proved crate from reaching its private fields (the compiler enforces this; Verus does not)",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub schema: String,
    pub kind: String,
    pub claim: ClaimRef,
    pub subject: Subject,
    pub outcome: String,
    pub strength: Option<String>,
    pub produced_by: ProducedBy,
    pub produced_at: String,
    pub body: Value,
    pub logs: Vec<LogRef>,
    pub not_proven: Vec<String>,
    /// Stored as the contract's single `signature` object (contract 2),
    /// absent while unsigned. Kept as a list in Rust so code written
    /// against the earlier shape still builds; it never holds more than one.
    #[serde(
        rename = "signature",
        default,
        skip_serializing_if = "Vec::is_empty",
        with = "one_signature"
    )]
    pub signatures: Vec<Signature>,
}

mod one_signature {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use super::Signature;

    pub fn serialize<S: Serializer>(v: &[Signature], s: S) -> Result<S::Ok, S::Error> {
        match v {
            [one] => one.serialize(s),
            _ => Err(serde::ser::Error::custom(
                "a record has exactly one signature",
            )),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Signature>, D::Error> {
        Ok(vec![Signature::deserialize(d)?])
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimRef {
    pub id: String,
    pub claim_sha256: String,
    pub says: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subject {
    pub repo: String,
    pub commit: String,
    pub tree_hash: String,
    pub base_commit: Option<String>,
    pub deps_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProducedBy {
    pub role: String,
    pub tool: String,
    pub session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LogRef {
    pub path: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    pub alg: String,
    pub key_id: String,
    pub public_key: String,
    pub sig: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestBody {
    pub after: StepRecord,
    /// The old-code run that earns `shown`. vibecheck-proof only records
    /// already-true claims, so these stay null; they are written out so the
    /// body round-trips through the core's checker.
    pub before: Option<StepRecord>,
    pub fails_with: Option<String>,
    pub matched_line: Option<String>,
}

/// What a reader works out from a record and its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub outcome: &'static str,
    pub strength: Option<&'static str>,
    /// Why it does not hold, in plain words; empty when it holds.
    pub why_not: Vec<String>,
}

pub fn step_succeeded(s: &StepRecord) -> bool {
    s.exit_code == Some(0) && !s.timed_out && !s.log_limit_exceeded
}

pub fn deps_sha256(inputs: &[Input]) -> String {
    let mut sorted: Vec<&Input> = inputs.iter().collect();
    sorted.sort_by(|a, b| a.path.as_bytes().cmp(b.path.as_bytes()));
    let mut text = String::new();
    for i in sorted {
        text.push_str(&format!("{} {} {}\n", i.mode, i.blob, i.path));
    }
    sha256_hex(text.as_bytes())
}

/// The outcome and strength that follow from a record's body and log.
pub fn recompute(kind: &str, body: &Value, log: &str) -> Result<Verdict, String> {
    match kind {
        "test" => {
            let b: TestBody =
                serde_json::from_value(body.clone()).map_err(|e| format!("test body: {e}"))?;
            Ok(if step_succeeded(&b.after) {
                Verdict {
                    outcome: "holds",
                    strength: Some("checked"),
                    why_not: vec![],
                }
            } else {
                Verdict {
                    outcome: "broken",
                    strength: None,
                    why_not: vec![failed_step(&b.after)],
                }
            })
        }
        "proof" => {
            let b: ProofBody =
                serde_json::from_value(body.clone()).map_err(|e| format!("proof body: {e}"))?;
            recompute_proof(&b, log)
        }
        other => Err(format!("vibecheck-proof does not read {other:?} records")),
    }
}

fn failed_step(s: &StepRecord) -> String {
    if s.timed_out {
        "it ran out of time".into()
    } else if s.log_limit_exceeded {
        "its log grew past the limit".into()
    } else {
        match s.exit_code {
            Some(c) => format!("it exited with {c}"),
            None => "it was killed by a signal".into(),
        }
    }
}

/// The core's rule, so this tool and every other reader agree.
fn recompute_proof(b: &ProofBody, log: &str) -> Result<Verdict, String> {
    let (outcome, strength, why_not) = proof_verdict(b, log)?;
    Ok(Verdict {
        outcome: outcome.as_str(),
        strength: strength.map(Strength::as_str),
        why_not,
    })
}

/// The strength label a record of this kind earns when it holds.
pub fn kind_label(kind: &str) -> Option<&'static str> {
    match kind {
        "test" => Some("checked"),
        "proof" => Some("proved"),
        _ => None,
    }
}

pub fn short(hex: &str) -> &str {
    hex.get(..12).unwrap_or(hex)
}

pub fn not_proven(kind: &str, extra: &[String]) -> Vec<String> {
    let mut out: Vec<String> = NOT_PROVEN_ALL.iter().map(|s| s.to_string()).collect();
    if kind == "proof" {
        out.extend(NOT_PROVEN_PROOF.iter().map(|s| s.to_string()));
    }
    for e in extra {
        if !out.contains(e) {
            out.push(e.clone());
        }
    }
    out
}

fn unsigned_value(r: &Record) -> Result<Value, String> {
    let mut v = serde_json::to_value(r).map_err(|e| format!("cannot encode record: {e}"))?;
    if let Some(o) = v.as_object_mut() {
        o.remove("signature");
    }
    Ok(v)
}

/// SHA-256 of the record's file bytes, signature included; it names the
/// record's directory, the same way the core's checker names it.
pub fn record_sha256(r: &Record) -> Result<String, String> {
    Ok(sha256_hex(&file_bytes(r)?))
}

pub fn sign_record(r: &mut Record, key: &SigningKey) -> Result<(), String> {
    let message = canonical_bytes(&unsigned_value(r)?)?;
    let public = key.verifying_key();
    r.signatures = vec![Signature {
        alg: "ed25519".into(),
        key_id: key_id(&public),
        public_key: vibecheck_core::digest::base64_encode(public.as_bytes()),
        sig: sign(key, &message),
    }];
    Ok(())
}

pub fn file_bytes(r: &Record) -> Result<Vec<u8>, String> {
    let v = serde_json::to_value(r).map_err(|e| format!("cannot encode record: {e}"))?;
    let mut bytes = canonical_bytes(&v)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Parses a stored record and checks everything that needs only the record
/// and its logs: exact canonical bytes, the producer signature, log hashes,
/// and the stated outcome against the recomputed one. `log_of` returns a
/// log's bytes by its path in the record's directory.
pub fn check(
    bytes: &[u8],
    log_of: &dyn Fn(&str) -> Option<Vec<u8>>,
) -> Result<(Record, Verdict), String> {
    if bytes.len() > MAX_RECORD_BYTES {
        return Err("record is too large".into());
    }
    let r: Record = serde_json::from_slice(bytes).map_err(|e| format!("not a record: {e}"))?;
    if file_bytes(&r)? != bytes {
        return Err("the file is not the record's canonical bytes".into());
    }
    check_shape(&r)?;
    let message = canonical_bytes(&unsigned_value(&r)?)?;
    let producer = r
        .signatures
        .first()
        .ok_or("the record has no producer signature")?;
    let key = decode_public_key(&producer.public_key)?;
    if key.key_id != producer.key_id {
        return Err("the signature's key id does not match its key".into());
    }
    verify(&key.key, &message, &producer.sig)
        .map_err(|_| "the producer signature does not match".to_string())?;
    let mut main_log = String::new();
    for l in &r.logs {
        let data = log_of(&l.path).ok_or(format!("log {} is missing", l.path))?;
        if data.len() > MAX_LOG_BYTES || sha256_hex(&data) != l.sha256 {
            return Err(format!("log {} was changed", l.path));
        }
        if l.path == LOG_PATH {
            main_log = String::from_utf8_lossy(&data).into_owned();
        }
    }
    let after_log = r.body.pointer("/after/log_sha256").and_then(Value::as_str);
    if after_log
        != r.logs
            .iter()
            .find(|l| l.path == LOG_PATH)
            .map(|l| l.sha256.as_str())
    {
        return Err("the checker's step does not point at the stored log".into());
    }
    let v = recompute(&r.kind, &r.body, &main_log)?;
    // A record that does not hold still names its kind's label (contract
    // 6); only holding records count, and `Verdict::strength` says that.
    let label = v.strength.or(kind_label(&r.kind));
    if v.outcome != r.outcome || label != r.strength.as_deref() {
        return Err(format!(
            "it says {} / {:?}, but its body and log give {} / {:?}",
            r.outcome, r.strength, v.outcome, v.strength
        ));
    }
    Ok((r, v))
}

fn check_shape(r: &Record) -> Result<(), String> {
    if r.schema != SCHEMA {
        return Err(format!("schema {:?} is not {SCHEMA}", r.schema));
    }
    if !is_lower_hex(&r.claim.claim_sha256, 64) || !is_lower_hex(&r.subject.deps_sha256, 64) {
        return Err("bad claim or deps hash".into());
    }
    if !is_git_oid(&r.subject.commit) || !is_git_oid(&r.subject.tree_hash) {
        return Err("bad commit or tree id".into());
    }
    let mut need = not_proven(&r.kind, &[]);
    if r.kind == "proof" {
        for key in ["assumed", "unchecked"] {
            let lines = r
                .body
                .get(key)
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            need.extend(lines.iter().filter_map(Value::as_str).map(str::to_string));
        }
    }
    if let Some(missing) = need.iter().find(|n| !r.not_proven.contains(n)) {
        return Err(format!("not_proven leaves out {missing:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verus_log::{END, START, STRICT_COMMAND};
    use vibecheck_core::keys::signing_key_from_seed;

    fn step(exit: i32, log: &str) -> StepRecord {
        StepRecord {
            id: "proof".into(),
            kind: "proof".into(),
            command: "./scripts/verus-verify.sh x".into(),
            required: true,
            exit_code: Some(exit),
            signal: None,
            timed_out: false,
            log_limit_exceeded: false,
            duration_ms: 10,
            log_path: LOG_PATH.into(),
            log_sha256: sha256_hex(log.as_bytes()),
        }
    }

    fn verus_log(ok: bool) -> String {
        format!(
            "{STRICT_COMMAND} --time-expanded   (in x)\n{START}\n{}\n{END}\n",
            serde_json::json!({
                "verification-results": {"success": ok, "verified": 5, "errors": if ok {0} else {1},
                    "encountered-error": !ok, "encountered-vir-error": false},
                "verus": {"version": "v", "commit": "c"},
                "times-ms": {"smt": {"smt-run-module-times": [{"function-breakdown": [
                    {"function": "h::Store::read_record", "success": ok}]}]}}
            })
        )
    }

    fn body(log: &str, ok: bool, pinned: Option<&str>) -> ProofBody {
        let statement = "// proved: h::Store::read_record\npub fn read_record()".to_string();
        ProofBody {
            after: step(if ok { 0 } else { 1 }, log),
            checker: Checker {
                name: "verus".into(),
                version: "v".into(),
                commit: "c".into(),
                strict: true,
                success: ok,
                verified: 5,
                errors: if ok { 0 } else { 1 },
            },
            functions: vec![FunctionResult {
                name: "h::Store::read_record".into(),
                proved: ok,
            }],
            statement_sha256: sha256_hex(statement.as_bytes()),
            statement,
            statement_pinned: pinned.map(str::to_string),
            assumed: vec![],
            unchecked: vec![],
            inputs: vec![],
        }
    }

    fn record(log: &str, b: &ProofBody) -> Vec<u8> {
        let body = serde_json::to_value(b).unwrap();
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
    fn a_clean_pinned_proof_is_proved() {
        let log = verus_log(true);
        let b = body(&log, true, None);
        let pin = b.statement_sha256.clone();
        let bytes = record(&log, &body(&log, true, Some(&pin)));
        let (_, v) = check(&bytes, &|_| Some(log.clone().into_bytes())).unwrap();
        assert_eq!((v.outcome, v.strength), ("holds", Some("proved")));
    }

    #[test]
    fn failed_unpinned_or_repinned_proofs_do_not_hold() {
        let log = verus_log(true);
        let v = recompute(
            "proof",
            &serde_json::to_value(body(&log, true, None)).unwrap(),
            &log,
        )
        .unwrap();
        assert_eq!(v.outcome, "inconclusive");
        let other = "e".repeat(64);
        let v = recompute(
            "proof",
            &serde_json::to_value(body(&log, true, Some(&other))).unwrap(),
            &log,
        )
        .unwrap();
        assert!(v.why_not[0].contains("different statement"));
        let bad = verus_log(false);
        let pin = body(&bad, false, None).statement_sha256;
        let v = recompute(
            "proof",
            &serde_json::to_value(body(&bad, false, Some(&pin))).unwrap(),
            &bad,
        )
        .unwrap();
        assert_eq!(v.outcome, "inconclusive");
        let lax = log.replace("--no-cheating ", "");
        let mut b = body(&lax, true, Some(&pin));
        b.checker.strict = false;
        let v = recompute("proof", &serde_json::to_value(b).unwrap(), &lax).unwrap();
        assert!(v.why_not.iter().any(|w| w.contains("strict")));
    }

    #[test]
    fn tampering_is_caught() {
        let log = verus_log(true);
        let pin = body(&log, true, None).statement_sha256;
        let bytes = record(&log, &body(&log, true, Some(&pin)));
        // An edited log.
        let edited = log.replace("\"verified\":5", "\"verified\":6");
        assert!(check(&bytes, &|_| Some(edited.clone().into_bytes())).is_err());
        // A record claiming a proof the log does not show, re-signed by its producer.
        let failing = verus_log(false);
        let mut lying = body(&failing, true, Some(&pin));
        lying.after = step(0, &failing);
        let lie = serde_json::to_value(&lying).unwrap();
        assert!(recompute("proof", &lie, &failing).is_err());
        // An edited outcome breaks the signature.
        let text = String::from_utf8(bytes)
            .unwrap()
            .replace("\"outcome\":\"holds\"", "\"outcome\":\"broken\"");
        assert!(check(text.as_bytes(), &|_| Some(log.clone().into_bytes())).is_err());
    }

    #[test]
    fn deps_hash_sorts_by_path() {
        let a = Input {
            mode: "100644".into(),
            blob: "1".repeat(40),
            path: "b".into(),
        };
        let b = Input {
            mode: "100644".into(),
            blob: "2".repeat(40),
            path: "a".into(),
        };
        assert_eq!(deps_sha256(&[a.clone(), b.clone()]), deps_sha256(&[b, a]));
        assert_eq!(
            deps_sha256(&[]),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
