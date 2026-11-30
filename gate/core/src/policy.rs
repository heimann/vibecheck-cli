//! The owner's policy and approvals. Both are signed with the owner's key,
//! which the authoring agent does not hold. The gate keeps the owner's
//! public key in its own state, set once by `init`.
//!
//! A policy carries a serial. The gate remembers the highest serial it has
//! accepted and refuses anything lower, so an old, looser policy cannot be
//! replayed.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use vibecheck_core::bundle::canonical_bytes;
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::{decode_public_key, verify, TrustedKey};

use crate::limits::{
    MAX_APPROVAL_BYTES, MAX_APPROVAL_ITEMS, MAX_KEYS, MAX_PATTERNS, MAX_POLICY_BYTES, MAX_RULES,
    MAX_TEXT_BYTES,
};
use crate::strength::{parse_strength, Strength, Trust};

pub const APPROVAL_SCHEMA: &str = "vibecheck/gate-approval/v1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPolicy {
    version: u64,
    serial: u64,
    /// The lowest trust any counted record may have. Default countersigned.
    trust: Option<String>,
    /// Ledger public keys (base64) whose countersignatures count.
    ledger_keys: Option<Vec<String>>,
    /// Signers whose run bundles count; empty means any key.
    bundle_keys: Option<Vec<String>>,
    /// Ship only with a valid passing run bundle for the exact tree. Default true.
    require_bundle: Option<bool>,
    /// "deps": evidence counts wherever the claim's dependencies are
    /// unchanged. "tree": only at the exact tree it ran on. Default "deps".
    reuse_evidence: Option<String>,
    /// Changed files that need an owner approval for their exact content.
    protected: Option<Vec<String>>,
    /// Changed files that some claim must depend on.
    coverage: Option<Vec<String>>,
    /// Claim changes that need an owner approval: any of "added",
    /// "changed", "retired". Default all three.
    hold: Option<Vec<String>>,
    /// "rollback" or "flag" when production contradicts a live claim.
    on_violation: Option<String>,
    #[serde(default)]
    rule: Vec<RawRule>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    /// A claim falls under the rule if it depends on any file matching these.
    paths: Vec<String>,
    /// Labels each such claim must carry, on top of its own required_strength.
    require: Option<Vec<String>>,
    /// The lowest trust counted for such claims.
    trust: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reuse {
    Deps,
    Tree,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OnViolation {
    Rollback,
    Flag,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hold {
    Added,
    Changed,
    Retired,
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub paths: Vec<Pattern>,
    pub require: Vec<Strength>,
    pub trust: Option<Trust>,
}

#[derive(Clone, Debug)]
pub struct Policy {
    pub serial: u64,
    /// SHA-256 of the policy file, for the log.
    pub sha256: String,
    pub trust: Trust,
    pub ledger_keys: Vec<TrustedKey>,
    pub bundle_keys: Vec<TrustedKey>,
    pub require_bundle: bool,
    pub reuse: Reuse,
    pub protected: Vec<Pattern>,
    pub coverage: Vec<Pattern>,
    pub hold: Vec<Hold>,
    pub on_violation: OnViolation,
    pub rules: Vec<Rule>,
}

/// A path pattern in the same syntax as `depends_on`, matched by the core.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pattern(String);

impl Pattern {
    pub fn matches(&self, path: &str) -> bool {
        self.0 == "**" || crate::claims::path_matches(&self.0, path)
    }
}

fn patterns(list: Option<Vec<String>>, what: &str) -> Result<Vec<Pattern>, String> {
    let list = list.unwrap_or_default();
    if list.len() > MAX_PATTERNS {
        return Err(format!("policy: more than {MAX_PATTERNS} {what} paths"));
    }
    for p in &list {
        let bad = p.is_empty()
            || p.len() > 512
            || p.starts_with('/')
            || p.split('/').any(|s| s == ".." || s == ".");
        if bad {
            return Err(format!("policy: {what}: path {p:?} is not allowed"));
        }
    }
    Ok(list.into_iter().map(Pattern).collect())
}

fn keys(list: Option<Vec<String>>, what: &str) -> Result<Vec<TrustedKey>, String> {
    let list = list.unwrap_or_default();
    if list.len() > MAX_KEYS {
        return Err(format!("policy: more than {MAX_KEYS} {what}"));
    }
    list.iter()
        .map(|k| decode_public_key(k).map_err(|e| format!("policy: {what}: {e}")))
        .collect()
}

fn rule(r: RawRule) -> Result<Rule, String> {
    let require = r
        .require
        .unwrap_or_default()
        .iter()
        .map(|s| parse_strength(s))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("policy: rule: {e}"))?;
    let paths = patterns(Some(r.paths), "rule")?;
    if paths.is_empty() {
        return Err("policy: a rule must name at least one path".into());
    }
    let trust = r.trust.as_deref().map(Trust::parse).transpose()?;
    Ok(Rule {
        paths,
        require,
        trust,
    })
}

pub fn parse(bytes: &[u8]) -> Result<Policy, String> {
    if bytes.len() as u64 > MAX_POLICY_BYTES {
        return Err(format!("policy is larger than {MAX_POLICY_BYTES} bytes"));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "policy is not UTF-8".to_string())?;
    let raw: RawPolicy = toml::from_str(text).map_err(|e| format!("policy: {e}"))?;
    if raw.version != 0 {
        return Err("policy: version must be 0".into());
    }
    if raw.rule.len() > MAX_RULES {
        return Err(format!("policy: more than {MAX_RULES} rules"));
    }
    let rules = raw
        .rule
        .into_iter()
        .map(rule)
        .collect::<Result<Vec<_>, _>>()?;
    let hold = raw
        .hold
        .unwrap_or_else(|| vec!["added".into(), "changed".into(), "retired".into()])
        .iter()
        .map(|h| match h.as_str() {
            "added" => Ok(Hold::Added),
            "changed" => Ok(Hold::Changed),
            "retired" => Ok(Hold::Retired),
            _ => Err(format!(
                "policy: hold {h:?} is not added, changed or retired"
            )),
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Policy {
        serial: raw.serial,
        sha256: sha256_hex(bytes),
        trust: Trust::parse(raw.trust.as_deref().unwrap_or("countersigned"))?,
        ledger_keys: keys(raw.ledger_keys, "ledger_keys")?,
        bundle_keys: keys(raw.bundle_keys, "bundle_keys")?,
        require_bundle: raw.require_bundle.unwrap_or(true),
        reuse: match raw.reuse_evidence.as_deref().unwrap_or("deps") {
            "deps" => Reuse::Deps,
            "tree" => Reuse::Tree,
            other => {
                return Err(format!(
                    "policy: reuse_evidence {other:?} is not deps or tree"
                ))
            }
        },
        protected: patterns(raw.protected, "protected")?,
        coverage: patterns(raw.coverage, "coverage")?,
        hold,
        on_violation: match raw.on_violation.as_deref().unwrap_or("rollback") {
            "rollback" => OnViolation::Rollback,
            "flag" => OnViolation::Flag,
            other => {
                return Err(format!(
                    "policy: on_violation {other:?} is not rollback or flag"
                ))
            }
        },
        rules,
    })
}

/// What the owner signs for a policy: its exact bytes, under a label so a
/// policy signature can never be passed off as an approval or the reverse.
pub fn policy_message(bytes: &[u8]) -> Vec<u8> {
    let mut m = b"vibecheck-gate policy v1\n".to_vec();
    m.extend_from_slice(bytes);
    m
}

/// A policy whose signature checks against the owner's key.
pub fn check_signed(bytes: &[u8], sig_b64: &str, owner: &TrustedKey) -> Result<Policy, String> {
    verify(&owner.key, &policy_message(bytes), sig_b64.trim())
        .map_err(|_| "the policy is not signed by the owner's key".to_string())?;
    parse(bytes)
}

/// An owner approval: a list of items, each binding one thing to its exact
/// content, so an approval never carries over to a later edit.
///
/// - `file <path> <blob id>` (or `deleted` for a removal): a protected file.
/// - `claim <id> <claim_sha256>`: adding or changing a claim to this definition.
/// - `retire <id>`: removing a claim.
/// - `retire-record <id> <sha>`: retiring claim `<id>`'s record `<sha>`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub schema: String,
    pub items: Vec<String>,
    /// Self-reported by the owner, for people reading the log.
    pub note: String,
    pub signature: ApprovalSignature,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovalSignature {
    pub alg: String,
    pub key_id: String,
    pub sig: String,
}

/// The bytes the owner signs for an approval: canonical JSON without `signature`.
pub fn approval_message(value: &Value) -> Result<Vec<u8>, String> {
    let mut v = value.clone();
    v.as_object_mut()
        .ok_or("approval is not a JSON object")?
        .remove("signature")
        .ok_or("approval has no signature")?;
    let mut m = b"vibecheck-gate approval v1\n".to_vec();
    m.extend(canonical_bytes(&v)?);
    Ok(m)
}

pub fn check_approval(bytes: &[u8], owner: &TrustedKey) -> Result<Approval, String> {
    if bytes.len() as u64 > MAX_APPROVAL_BYTES {
        return Err("approval is too large".into());
    }
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("approval is not JSON: {e}"))?;
    let a: Approval =
        serde_json::from_value(value.clone()).map_err(|e| format!("approval: {e}"))?;
    if a.schema != APPROVAL_SCHEMA
        || a.items.is_empty()
        || a.items.len() > MAX_APPROVAL_ITEMS
        || a.note.len() > MAX_TEXT_BYTES
        || a.signature.alg != "ed25519"
        || a.signature.key_id != owner.key_id
    {
        return Err("approval is malformed or not by the owner's key".into());
    }
    for item in &a.items {
        check_item(item)?;
    }
    verify(&owner.key, &approval_message(&value)?, &a.signature.sig)
        .map_err(|_| "approval signature does not match".to_string())?;
    Ok(a)
}

fn check_item(item: &str) -> Result<(), String> {
    let parts: Vec<&str> = item.split(' ').collect();
    let ok = match parts.as_slice() {
        ["file", path, oid] => !path.is_empty() && !oid.is_empty(),
        ["claim", id, sha] => vibecheck_core::config::check_id(id).is_ok() && sha.len() == 64,
        ["retire", id] => vibecheck_core::config::check_id(id).is_ok(),
        ["retire-record", id, sha] => {
            vibecheck_core::config::check_id(id).is_ok()
                && sha.len() == 64
                && sha.bytes().all(|b| b.is_ascii_hexdigit())
        }
        _ => false,
    };
    if ok && item.len() <= MAX_TEXT_BYTES {
        Ok(())
    } else {
        Err(format!("approval item {item:?} is not one the gate knows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibecheck_core::keys::{encode_public_key, sign, signing_key_from_seed};

    #[test]
    fn defaults_are_strict_and_signature_binds_bytes() {
        let p = parse(b"version = 0\nserial = 1\n").unwrap();
        assert_eq!(p.trust, Trust::Countersigned);
        assert!(p.require_bundle);
        assert_eq!(p.hold.len(), 3);
        assert_eq!(p.on_violation, OnViolation::Rollback);
        let owner = signing_key_from_seed([1; 32]);
        let public = decode_public_key(&encode_public_key(&owner.verifying_key())).unwrap();
        let bytes = b"version = 0\nserial = 2\ntrust = \"self-signed\"\n";
        let sig = sign(&owner, &policy_message(bytes));
        assert!(check_signed(bytes, &sig, &public).is_ok());
        let edited = b"version = 0\nserial = 9\ntrust = \"self-signed\"\n";
        assert!(check_signed(edited, &sig, &public).is_err());
        let agent = signing_key_from_seed([2; 32]);
        let forged = sign(&agent, &policy_message(edited));
        assert!(check_signed(edited, &forged, &public).is_err());
        assert!(parse(b"version = 0\nserial = 1\nloose = true\n").is_err());
    }
}
