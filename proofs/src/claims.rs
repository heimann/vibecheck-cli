//! `claims.toml`, as the claims and evidence contract (contract 1) defines
//! it, plus the draft `[claim.proof]` table this crate adds for proof claims.
//!
//! A claim's identity is its definition: `claim_sha256` hashes the canonical
//! JSON of the parsed table with every default filled in, so rewording the
//! sentence, changing its test, or re-pinning its proved statement makes all
//! earlier evidence stale.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use vibecheck_core::bundle::canonical_bytes;
use vibecheck_core::digest::{is_lower_hex, sha256_hex};

pub const MAX_CLAIMS_BYTES: usize = 256 * 1024;
pub const MAX_CLAIMS: usize = 256;
pub const MAX_ID_BYTES: usize = 64;
pub const MAX_SAYS_BYTES: usize = 1024;
pub const MAX_PATTERNS: usize = 256;
pub const MAX_FUNCTIONS: usize = 64;
pub const MAX_ASSUMES: usize = 32;
pub const MAX_TIMEOUT_SECS: u64 = 3600;
pub const DEFAULT_TIMEOUT_SECS: u64 = 300;

/// The strength labels of contract 1, in plain words. Never rounded up.
pub const STRENGTHS: &[(&str, &str)] = &[
    ("checked", "a test passes on this code"),
    (
        "shown",
        "its test failed on the old code and passes on the new",
    ),
    (
        "shown_broadly",
        "it held across many generated inputs, or old and new behaved the same on them",
    ),
    (
        "reviewed",
        "a second agent changed the code on purpose, and the evidence caught every change",
    ),
    ("proved", "a proof checker accepted it (self-declared)"),
    ("observed", "the running app was watched and it held"),
    (
        "probed",
        "vibecheck's own servers tried it from outside, as a user or attacker would, and it held",
    ),
];

const KINDS: &[&str] = &["test", "simulation", "proof"];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    #[serde(default)]
    claim: Vec<Claim>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub id: String,
    pub says: String,
    #[serde(default = "whole_tree")]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default = "checked")]
    pub required_strength: String,
    #[serde(default)]
    pub test: Option<Test>,
    /// Draft: only proof claims have it, and claims without it hash exactly
    /// as contract 1 says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<Proof>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Test {
    pub run: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub fails_with: Option<String>,
    #[serde(default)]
    pub already_true: bool,
    #[serde(default = "default_timeout")]
    pub timeout_secs: u64,
    #[serde(default = "test_kind")]
    pub kind: String,
}

/// What a proof claim pins: which proved functions carry it, and the exact
/// statement (their signatures and specs, and every definition those
/// mention) a person read and accepted as meaning the sentence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proof {
    /// The Verus crate's directory, relative to the repo root.
    #[serde(rename = "crate")]
    pub crate_dir: String,
    /// Fully qualified, as Verus names them: `health_core::Store::read_record`.
    pub functions: Vec<String>,
    /// `vibecheck-proof statement <id>` prints it. Absent: nothing is pinned
    /// yet, so the claim can never hold.
    #[serde(default)]
    pub statement_sha256: Option<String>,
    /// What this proof takes for granted beyond the fixed list every Verus
    /// proof carries, in the author's words.
    #[serde(default)]
    pub assumes: Vec<String>,
}

fn whole_tree() -> Vec<String> {
    vec!["**".to_string()]
}
fn checked() -> String {
    "checked".to_string()
}
fn default_timeout() -> u64 {
    DEFAULT_TIMEOUT_SECS
}
fn test_kind() -> String {
    "test".to_string()
}

impl Claim {
    pub fn claim_sha256(&self) -> Result<String, String> {
        let value = serde_json::to_value(self).map_err(|e| format!("cannot encode claim: {e}"))?;
        Ok(sha256_hex(&canonical_bytes(&value)?))
    }

    pub fn kind(&self) -> Option<&str> {
        self.test.as_ref().map(|t| t.kind.as_str())
    }

    /// Whether `depends_on` is the author's narrower say-so (contract 1:
    /// every view of such a claim carries that caveat).
    pub fn narrowed(&self) -> bool {
        self.depends_on != whole_tree()
    }
}

pub fn parse(text: &str) -> Result<Vec<Claim>, String> {
    if text.len() > MAX_CLAIMS_BYTES {
        return Err(format!("claims file is over {MAX_CLAIMS_BYTES} bytes"));
    }
    let file: File = toml::from_str(text).map_err(|e| format!("claims file: {e}"))?;
    if file.version != 0 {
        return Err(format!("claims file version {} is not 0", file.version));
    }
    if file.claim.len() > MAX_CLAIMS {
        return Err(format!("more than {MAX_CLAIMS} claims"));
    }
    let mut ids = BTreeSet::new();
    for c in &file.claim {
        check_claim(c).map_err(|e| format!("claim {:?}: {e}", c.id))?;
        if !ids.insert(c.id.as_str()) {
            return Err(format!("claim {:?} is defined twice", c.id));
        }
    }
    for c in &file.claim {
        if let Some(n) = c.needs.iter().find(|n| !ids.contains(n.as_str())) {
            return Err(format!(
                "claim {:?} needs {n:?}, which is not defined",
                c.id
            ));
        }
    }
    Ok(file.claim)
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || (i > 0 && (b == b'-' || b == b'_'))
        })
}

fn check_claim(c: &Claim) -> Result<(), String> {
    if !valid_id(&c.id) {
        return Err("id must be lowercase letters, digits, - and _, at most 64 bytes".into());
    }
    if c.says.trim().is_empty() || c.says.len() > MAX_SAYS_BYTES {
        return Err(format!("says must be 1 to {MAX_SAYS_BYTES} bytes"));
    }
    if c.depends_on.is_empty() || c.depends_on.len() > MAX_PATTERNS {
        return Err(format!("depends_on must list 1 to {MAX_PATTERNS} paths"));
    }
    if !STRENGTHS.iter().any(|(s, _)| *s == c.required_strength) {
        return Err(format!(
            "unknown required_strength {:?}",
            c.required_strength
        ));
    }
    if let Some(t) = &c.test {
        check_test(t)?;
    }
    match (&c.proof, c.kind()) {
        (Some(p), Some("proof")) => {
            check_proof(p)?;
            let whole = format!("{}/**", p.crate_dir.trim_end_matches('/'));
            if !c.depends_on.iter().any(|d| *d == "**" || *d == whole) {
                return Err(format!("depends_on must include {whole:?}, so any change to the proved crate makes its proofs stale"));
            }
            Ok(())
        }
        (None, Some("proof")) => Err("a proof claim needs a [claim.proof] table".into()),
        (Some(_), _) => Err("[claim.proof] needs test.kind = \"proof\"".into()),
        (None, _) => Ok(()),
    }
}

fn check_test(t: &Test) -> Result<(), String> {
    if t.run.trim().is_empty() || t.run.len() > 4096 {
        return Err("test.run must be 1 to 4096 bytes".into());
    }
    if !KINDS.contains(&t.kind.as_str()) {
        return Err(format!("unknown test.kind {:?}", t.kind));
    }
    if t.timeout_secs == 0 || t.timeout_secs > MAX_TIMEOUT_SECS {
        return Err(format!("test.timeout_secs must be 1 to {MAX_TIMEOUT_SECS}"));
    }
    if t.files.len() > MAX_PATTERNS {
        return Err(format!("test.files lists more than {MAX_PATTERNS} paths"));
    }
    if t.files.is_empty() && !t.already_true {
        return Err("test.files may be empty only when already_true (contract 7)".into());
    }
    if t.fails_with.is_none() && !t.already_true {
        return Err("test needs fails_with unless already_true".into());
    }
    Ok(())
}

fn check_proof(p: &Proof) -> Result<(), String> {
    if p.crate_dir.is_empty() || p.crate_dir.starts_with('/') || p.crate_dir.contains("..") {
        return Err("proof.crate must be a path inside the repo".into());
    }
    if p.functions.is_empty() || p.functions.len() > MAX_FUNCTIONS {
        return Err(format!("proof.functions must list 1 to {MAX_FUNCTIONS}"));
    }
    if p.functions.iter().any(|f| f.split("::").count() < 2) {
        return Err("proof.functions must be crate-qualified, like my_crate::f".into());
    }
    if let Some(h) = &p.statement_sha256 {
        if !is_lower_hex(h, 64) {
            return Err("proof.statement_sha256 must be 64 lowercase hex digits".into());
        }
    }
    if p.assumes.len() > MAX_ASSUMES {
        return Err(format!("proof.assumes lists more than {MAX_ASSUMES}"));
    }
    Ok(())
}

/// Whether evidence carrying `label` meets `required` (contract 1:
/// checked < shown < shown_broadly; reviewed, proved and observed each
/// stand alone).
pub fn meets(label: &str, required: &str) -> bool {
    const LADDER: &[&str] = &["checked", "shown", "shown_broadly"];
    let rank = |s: &str| LADDER.iter().position(|l| *l == s);
    match (rank(label), rank(required)) {
        (Some(have), Some(need)) => have >= need,
        _ => label == required,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROOF: &str = r#"
version = 0
[[claim]]
id = "read-needs-consent"
says = "Reads need consent."
depends_on = ["examples/health/core/**"]
required_strength = "proved"
[claim.test]
run = "./scripts/verus-verify.sh examples/health/core"
already_true = true
kind = "proof"
[claim.proof]
crate = "examples/health/core"
functions = ["health_core::Store::read_record"]
"#;

    #[test]
    fn defaults_are_filled_and_hashed() {
        let c = &parse(PROOF).unwrap()[0];
        assert_eq!(c.test.as_ref().unwrap().timeout_secs, 300);
        let plain = &parse("version = 0\n[[claim]]\nid = \"a\"\nsays = \"x\"\n").unwrap()[0];
        let v = serde_json::to_value(plain).unwrap();
        assert_eq!(
            String::from_utf8(canonical_bytes(&v).unwrap()).unwrap(),
            r#"{"depends_on":["**"],"id":"a","needs":[],"required_strength":"checked","says":"x","test":null}"#
        );
        assert!(!plain.narrowed() && c.narrowed());
    }

    #[test]
    fn rewording_or_repinning_changes_the_hash() {
        let base = parse(PROOF).unwrap()[0].claim_sha256().unwrap();
        let reworded = PROOF.replace("Reads need consent.", "Reads need consent!");
        assert_ne!(base, parse(&reworded).unwrap()[0].claim_sha256().unwrap());
        let pinned = PROOF.replace(
            "functions = [",
            &format!("statement_sha256 = \"{}\"\nfunctions = [", "a".repeat(64)),
        );
        assert_ne!(base, parse(&pinned).unwrap()[0].claim_sha256().unwrap());
    }

    #[test]
    fn rejects_bad_claims() {
        let unknown = PROOF.replace("kind = \"proof\"", "kind = \"proof\"\nsneaky = 1");
        assert!(parse(&unknown).is_err());
        let no_table = PROOF.split("[claim.proof]").next().unwrap().to_string();
        assert!(parse(&no_table).is_err());
        assert!(parse(&PROOF.replace("\"proved\"", "\"provd\"")).is_err());
        assert!(parse(&PROOF.replace("health_core::Store::read_record", "read_record")).is_err());
        let narrow = PROOF.replace("examples/health/core/**", "examples/health/core/src/lib.rs");
        assert!(
            parse(&narrow).is_err(),
            "a proof must depend on its whole crate"
        );
        let no_files = "version = 0\n[[claim]]\nid = \"a\"\nsays = \"x\"\n[claim.test]\nrun = \"t\"\nfails_with = \"F\"\n";
        assert!(
            parse(no_files).is_err(),
            "a new test with no files cannot be copied onto old code"
        );
        assert!(!valid_id("-x") && !valid_id("A") && valid_id("a-b_1"));
    }

    #[test]
    fn strength_ladder() {
        assert!(meets("shown_broadly", "checked"));
        assert!(!meets("checked", "shown"));
        assert!(meets("proved", "proved"));
        assert!(!meets("proved", "checked"), "proved stands alone");
        assert!(!meets("shown", "proved"));
    }
}
