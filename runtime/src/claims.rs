//! The runtime claims of a repo: each `claims.toml` claim with a
//! `[claim.runtime]` table (its probes, how many checks are enough, and the
//! environment that counts), plus `runtime-keys.toml`, which lists the keys
//! that may sign each environment's observations and what each claim's
//! probes do not see.

use std::collections::BTreeMap;

use ed25519_dalek::VerifyingKey;
use serde::Deserialize;

use crate::encoding::{base64_decode, sha256_hex};
use crate::limits::{MAX_CLAIMS, MAX_ID_BYTES, MAX_KEYS, MAX_PROBES, MAX_TEXT_BYTES};

pub const KEYS_FILE: &str = "runtime-keys.toml";
/// The earlier layout, read when a repo has no `KEYS_FILE`: the same keys,
/// with each claim's probes in `[[claim]]` entries instead of `[claim.runtime]`.
pub const LEGACY_FILE: &str = "runtime-claims.toml";

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    version: u32,
    app: String,
    #[serde(default)]
    evidence_key: Vec<RawKey>,
    /// Claim id to what its probes do not see.
    #[serde(default)]
    not_covered: BTreeMap<String, Vec<String>>,
    /// `LEGACY_FILE` only.
    #[serde(default)]
    claim: Vec<LegacyClaim>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct LegacyClaim {
    id: String,
    probes: Vec<String>,
    min_checks: u64,
    #[serde(default)]
    not_covered: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawKey {
    environment: String,
    public_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Claim {
    pub id: String,
    /// From `claims.toml`.
    pub says: String,
    pub probes: Vec<String>,
    /// Fewer checks than this, as worded now, is not enough to say it holds.
    pub min_checks: u64,
    /// Only this environment's evidence can make it hold.
    pub environment: String,
    /// What the probes do not see, shown with every result.
    pub not_covered: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EvidenceKey {
    pub environment: String,
    pub key: VerifyingKey,
    pub key_id: String,
}

#[derive(Debug, Clone)]
pub struct ClaimsFile {
    pub app: String,
    pub keys: Vec<EvidenceKey>,
    pub claims: Vec<Claim>,
}

impl ClaimsFile {
    /// `text` is `runtime-keys.toml`; `defined` is `claims.toml`, parsed by
    /// the core. Every claim with `[claim.runtime]` is a runtime claim.
    pub fn parse(text: &str, defined: &[vibecheck_core::claims::Claim]) -> Result<Self, String> {
        Self::parse_pinned(text, defined, &[])
    }

    /// As `parse`, but with `pins` (`environment=<base64 public key>`), when
    /// given, as the only keys: the file's keys are not read at all, so a
    /// reader that registered its own keys never trusts one edited into the
    /// repo, and a broken one there cannot stop its check.
    pub fn parse_pinned(
        text: &str,
        defined: &[vibecheck_core::claims::Claim],
        pins: &[String],
    ) -> Result<Self, String> {
        let raw: RawFile = toml::from_str(text).map_err(|e| format!("{KEYS_FILE}: {e}"))?;
        if raw.version != 0 {
            return Err(format!("{KEYS_FILE}: unknown version {}", raw.version));
        }
        check_name("app", &raw.app)?;
        let file_keys = if pins.is_empty() {
            raw.evidence_key.len()
        } else {
            0
        };
        if file_keys > MAX_KEYS || raw.not_covered.len() > MAX_CLAIMS {
            return Err(format!(
                "{KEYS_FILE}: at most {MAX_KEYS} keys and {MAX_CLAIMS} claims"
            ));
        }
        let mut claims = Vec::new();
        for d in defined {
            let Some(r) = &d.runtime else { continue };
            let claim = Claim {
                id: d.id.clone(),
                says: d.says.clone(),
                probes: r.probes.clone(),
                min_checks: r.min_observations,
                environment: r.environment.clone(),
                not_covered: raw.not_covered.get(&d.id).cloned().unwrap_or_default(),
            };
            check_claim(&claim)?;
            claims.push(claim);
        }
        legacy_claims(&raw.claim, defined, &mut claims)?;
        if let Some(id) = raw
            .not_covered
            .keys()
            .find(|id| !claims.iter().any(|c| &c.id == *id))
        {
            return Err(format!(
                "{KEYS_FILE}: not_covered names {id:?}, which has no [claim.runtime]"
            ));
        }
        if claims.len() > MAX_CLAIMS {
            return Err(format!("at most {MAX_CLAIMS} runtime claims"));
        }
        let keys = if pins.is_empty() {
            raw.evidence_key
                .iter()
                .map(parse_key)
                .collect::<Result<_, _>>()?
        } else {
            pinned_keys(pins)?
        };
        Ok(Self {
            app: raw.app,
            keys,
            claims,
        })
    }

    /// Replaces every key with `pins`.
    pub fn pin(&mut self, pins: &[String]) -> Result<(), String> {
        self.keys = pinned_keys(pins)?;
        Ok(())
    }

    /// The key listed for `environment` whose bytes are `public_key`.
    pub fn key_for(&self, environment: &str, public_key: &[u8]) -> Option<&EvidenceKey> {
        self.keys
            .iter()
            .find(|k| k.environment == environment && k.key.as_bytes().as_slice() == public_key)
    }
}

/// `[[claim]]` entries of the earlier `LEGACY_FILE` layout.
fn legacy_claims(
    legacy: &[LegacyClaim],
    defined: &[vibecheck_core::claims::Claim],
    claims: &mut Vec<Claim>,
) -> Result<(), String> {
    for l in legacy {
        let d = defined
            .iter()
            .find(|d| d.id == l.id)
            .ok_or_else(|| format!("runtime claims: {:?} is not in claims.toml", l.id))?;
        if d.runtime.is_some() || claims.iter().any(|c: &Claim| c.id == l.id) {
            return Err(format!("runtime claims: {:?} is defined twice", l.id));
        }
        let claim = Claim {
            id: d.id.clone(),
            says: d.says.clone(),
            probes: l.probes.clone(),
            min_checks: l.min_checks,
            environment: crate::judge::PRODUCTION.to_string(),
            not_covered: l.not_covered.clone(),
        };
        check_claim(&claim)?;
        claims.push(claim);
    }
    Ok(())
}

fn pinned_keys(pins: &[String]) -> Result<Vec<EvidenceKey>, String> {
    if pins.len() > MAX_KEYS {
        return Err(format!("at most {MAX_KEYS} pinned keys"));
    }
    pins.iter()
        .map(|p| {
            let (environment, public_key) = p
                .split_once('=')
                .ok_or_else(|| format!("--pin {p:?} must be environment=<base64 key>"))?;
            parse_key(&RawKey {
                environment: environment.to_string(),
                public_key: public_key.to_string(),
            })
        })
        .collect()
}

fn parse_key(raw: &RawKey) -> Result<EvidenceKey, String> {
    check_name("evidence key environment", &raw.environment)?;
    let bytes = base64_decode(&raw.public_key)?;
    let raw_key: [u8; 32] = bytes
        .try_into()
        .map_err(|_| format!("{} key must be 32 bytes", raw.environment))?;
    let key = VerifyingKey::from_bytes(&raw_key)
        .map_err(|e| format!("{} key is invalid: {e}", raw.environment))?;
    Ok(EvidenceKey {
        environment: raw.environment.clone(),
        key_id: sha256_hex(key.as_bytes()),
        key,
    })
}

fn check_claim(claim: &Claim) -> Result<(), String> {
    check_name("claim id", &claim.id)?;
    let what = format!("claim {:?}", claim.id);
    if claim.says.trim().is_empty() || claim.says.len() > MAX_TEXT_BYTES {
        return Err(format!("{what}: says must be 1 to {MAX_TEXT_BYTES} bytes"));
    }
    if claim.probes.is_empty() || claim.probes.len() > MAX_PROBES {
        return Err(format!("{what}: needs 1 to {MAX_PROBES} probes"));
    }
    for probe in &claim.probes {
        check_name("probe", probe)?;
    }
    if claim.min_checks == 0 {
        return Err(format!("{what}: min_checks must be at least 1"));
    }
    if claim.not_covered.len() > MAX_PROBES
        || claim.not_covered.iter().any(|n| n.len() > MAX_TEXT_BYTES)
    {
        return Err(format!("{what}: not_covered is too long"));
    }
    Ok(())
}

/// Ids, probes and environments: 1 to 64 bytes of `a-z`, `0-9`, `-`, `_`, `.`.
pub fn check_name(what: &str, s: &str) -> Result<(), String> {
    let ok = !s.is_empty()
        && s.len() <= MAX_ID_BYTES
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_.".contains(&b));
    if ok {
        Ok(())
    } else {
        Err(format!(
            "{what} {s:?} must be 1 to {MAX_ID_BYTES} bytes of a-z, 0-9, '-', '_', '.'"
        ))
    }
}
