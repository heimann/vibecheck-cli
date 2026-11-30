//! One signed evidence file from a running app. The signature covers exactly
//! the bytes of `payload`, a JSON text, so nothing is re-encoded to check it.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::claims::{check_name, ClaimsFile};
use crate::encoding::{base64_decode, sha256_hex};
use crate::limits::{MAX_OBSERVATIONS, MAX_TEXT_BYTES};

pub const SCHEMA: &str = "vibecheck/runtime-evidence/v0";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SignedFile {
    payload: String,
    alg: String,
    key_id: String,
    public_key: String,
    sig: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Payload {
    pub schema: String,
    pub app: String,
    pub environment: String,
    pub exported_at_ms: u64,
    pub from_ms: u64,
    pub to_ms: u64,
    /// The node that exported, as it reports itself.
    pub exporter: Exporter,
    /// Each claim's wording in the code that exported.
    pub claims: BTreeMap<String, String>,
    pub observations: Vec<Observation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Exporter {
    pub release: String,
    pub source_dirty: bool,
    pub boot: String,
}

/// How often one probe checked one claim over a period, and how often the
/// claim did not hold. `release` and `source_dirty` are self-reported by the
/// node that observed.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub id: u64,
    pub claim: String,
    pub probe: String,
    pub environment: String,
    pub release: String,
    pub source_dirty: bool,
    pub boot: String,
    pub from_ms: u64,
    pub to_ms: u64,
    pub checked: u64,
    pub violated: u64,
}

#[derive(Debug, Clone)]
pub struct Verified {
    pub payload: Payload,
    pub key_id: String,
}

/// Checks the file's signature against the key `claims` lists for the
/// environment the payload names, then the payload's shape.
pub fn verify(claims: &ClaimsFile, bytes: &[u8]) -> Result<Verified, String> {
    let file: SignedFile =
        serde_json::from_slice(bytes).map_err(|e| format!("not an evidence file: {e}"))?;
    if file.alg != "ed25519" {
        return Err(format!("unknown signature algorithm {:?}", file.alg));
    }
    let payload: Payload =
        serde_json::from_str(&file.payload).map_err(|e| format!("payload: {e}"))?;
    let public = base64_decode(&file.public_key)?;
    let key = claims
        .key_for(&payload.environment, &public)
        .ok_or_else(|| {
            format!(
                "signed by a key not listed or pinned for {:?}",
                payload.environment
            )
        })?;
    if file.key_id != key.key_id {
        return Err("key_id does not match the public key".into());
    }
    let sig: [u8; 64] = base64_decode(&file.sig)?
        .try_into()
        .map_err(|_| "signature must be 64 bytes".to_string())?;
    key.key
        .verify_strict(
            file.payload.as_bytes(),
            &ed25519_dalek::Signature::from_bytes(&sig),
        )
        .map_err(|_| "signature does not match the payload".to_string())?;
    check_payload(claims, &payload)?;
    Ok(Verified {
        payload,
        key_id: key.key_id.clone(),
    })
}

fn check_payload(claims: &ClaimsFile, p: &Payload) -> Result<(), String> {
    if p.schema != SCHEMA {
        return Err(format!("unknown schema {:?}", p.schema));
    }
    if p.app != claims.app {
        return Err(format!(
            "evidence for app {:?}, not {:?}",
            p.app, claims.app
        ));
    }
    if p.from_ms > p.to_ms || p.observations.len() > MAX_OBSERVATIONS {
        return Err("bad period or too many observations".into());
    }
    if p.claims.values().any(|s| s.len() > MAX_TEXT_BYTES) {
        return Err("a claim's wording is too long".into());
    }
    for o in &p.observations {
        check_observation(p, o).map_err(|e| format!("observation {}: {e}", o.id))?;
    }
    Ok(())
}

fn check_observation(p: &Payload, o: &Observation) -> Result<(), String> {
    check_name("claim", &o.claim)?;
    check_name("probe", &o.probe)?;
    if o.environment != p.environment {
        return Err(format!(
            "environment {:?} in a {:?} file",
            o.environment, p.environment
        ));
    }
    if o.violated > o.checked {
        return Err("more violations than checks".into());
    }
    if o.from_ms > o.to_ms || o.to_ms < p.from_ms || o.to_ms > p.to_ms {
        return Err("period outside the file's period".into());
    }
    if o.release.len() > MAX_TEXT_BYTES || o.boot.len() > MAX_TEXT_BYTES {
        return Err("release or boot too long".into());
    }
    Ok(())
}

pub fn file_id(bytes: &[u8]) -> String {
    sha256_hex(bytes)
}
