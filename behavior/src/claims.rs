//! The claims a change declares, read from `claims.toml` at the base and at the
//! new code. A claim declares which categories of behavior may differ with the
//! contract's table (contract 3):
//!
//! ```toml
//! [claim.compare]
//! declared = ["error_text"]   # categories named in behavior.toml
//! ```
//!
//! `declared = []` says nothing changes, such as for a refactor: its evidence
//! holds only when old and new behave the same.
//!
//! Only a claim that is new or reworded in this change can declare a
//! difference. A claim already at the base says what the code already did, so
//! letting it excuse a new difference would let an old sentence hide new
//! behavior. Unchanged claims are listed in the report, never used to declare.
//!
//! The fields of the contract's `[[claim]]` table are parsed so a typo is an
//! error, but `claim_sha256` here is this tool's own reading; the core
//! recomputes it when the record is added, and that value is the one that
//! counts.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::json;
use crate::limits;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    version: u32,
    #[serde(default)]
    claim: Vec<Claim>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    pub id: String,
    pub says: String,
    #[serde(default = "everything")]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub needs: Vec<String>,
    #[serde(default = "checked")]
    pub required_strength: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<toml::Table>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime: Option<toml::Table>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<toml::Table>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compare: Option<Compare>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proof: Option<toml::Table>,
}

fn everything() -> Vec<String> {
    vec!["**".into()]
}
fn checked() -> String {
    "checked".into()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Compare {
    pub declared: Vec<String>,
}

/// A claim from the new code, with what this tool needs to match it.
#[derive(Debug, Clone)]
pub struct Declared {
    pub claim: Claim,
    pub claim_sha256: String,
    /// New or reworded since the base, so it may declare differences.
    pub changed: bool,
}

pub fn parse(text: &str) -> Result<Vec<Claim>, String> {
    let file: File = toml::from_str(text).map_err(|e| format!("claims.toml: {e}"))?;
    if file.version != 0 {
        return Err(format!(
            "claims.toml: version {} is not supported",
            file.version
        ));
    }
    if file.claim.len() > limits::MAX_CLAIMS {
        return Err(format!(
            "claims.toml: more than {} claims",
            limits::MAX_CLAIMS
        ));
    }
    let mut ids = std::collections::BTreeSet::new();
    for c in &file.claim {
        let ok = !c.id.is_empty()
            && c.id.len() <= 64
            && c.id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
            && !c.id.starts_with(['-', '_']);
        if !ok {
            return Err(format!(
                "claims.toml: claim id `{}` is not a valid id",
                c.id
            ));
        }
        if !ids.insert(c.id.clone()) {
            return Err(format!("claims.toml: claim `{}` is defined twice", c.id));
        }
    }
    Ok(file.claim)
}

pub fn claim_sha256(claim: &Claim) -> Result<String, String> {
    let value = serde_json::to_value(claim).map_err(|e| format!("claim `{}`: {e}", claim.id))?;
    json::canonical_sha256(&value)
}

/// Joins the claims at the base and the new code.
pub fn declared(base: &[Claim], new: &[Claim]) -> Result<Vec<Declared>, String> {
    let mut before: BTreeMap<&str, String> = BTreeMap::new();
    for c in base {
        before.insert(c.id.as_str(), claim_sha256(c)?);
    }
    let mut out = Vec::new();
    for c in new {
        let sha = claim_sha256(c)?;
        let changed = before.get(c.id.as_str()) != Some(&sha);
        out.push(Declared {
            claim: c.clone(),
            claim_sha256: sha,
            changed,
        });
    }
    Ok(out)
}

/// Claims at the base that are gone from the new code.
pub fn retired(base: &[Claim], new: &[Claim]) -> Vec<String> {
    base.iter()
        .filter(|b| !new.iter().any(|n| n.id == b.id))
        .map(|b| b.id.clone())
        .collect()
}

/// The new or reworded claims that declare this category may differ.
pub fn covering(declared: &[Declared], category: &str) -> Vec<String> {
    declared
        .iter()
        .filter(|d| d.changed)
        .filter(|d| {
            d.claim
                .compare
                .as_ref()
                .is_some_and(|c| c.declared.iter().any(|x| x == category))
        })
        .map(|d| d.claim.id.clone())
        .collect()
}

pub fn says_value(d: &Declared) -> Value {
    serde_json::json!({
        "id": d.claim.id,
        "claim_sha256": d.claim_sha256,
        "says": d.claim.says,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = r#"
version = 0
[[claim]]
id = "old"
says = "Old behavior."
[claim.compare]
declared = ["stdout"]
"#;

    #[test]
    fn only_new_or_reworded_claims_declare() {
        let new_text = format!(
            "{BASE}\n[[claim]]\nid = \"links\"\nsays = \"Rows link.\"\n[claim.compare]\ndeclared = [\"href\"]\n"
        );
        let base = parse(BASE).unwrap();
        let new = parse(&new_text).unwrap();
        let d = declared(&base, &new).unwrap();
        assert_eq!(covering(&d, "href"), vec!["links".to_string()]);
        // "old" declares stdout but did not change, so it cannot excuse it.
        assert!(covering(&d, "stdout").is_empty());

        let reworded = BASE.replace("Old behavior.", "Old behavior, reworded.");
        let d = declared(&base, &parse(&reworded).unwrap()).unwrap();
        assert_eq!(covering(&d, "stdout"), vec!["old".to_string()]);
    }

    #[test]
    fn rejects_typos_and_duplicates() {
        assert!(parse(&BASE.replace("declared", "declare")).is_err());
        let body = BASE.replace("version = 0", "");
        let twice = format!("version = 0\n{body}{body}");
        assert!(parse(&twice).unwrap_err().contains("twice"));
        assert!(parse(&BASE.replace("\"old\"", "\"Old\"")).is_err());
        assert_eq!(retired(&parse(BASE).unwrap(), &[]), vec!["old".to_string()]);
    }
}
