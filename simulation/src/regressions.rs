//! Kept failures. Every failing case a run finds can be kept in a
//! regressions file (JSON lines, by convention `*.sim-regressions.jsonl`),
//! and every later run must replay each kept case and see it pass. Entries are
//! never removed: `audit` fails when one that was at the base is gone.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::digest::sha256_hex;
use crate::limits::*;
use crate::report::{check_id, check_name, Report};

/// The file name ending `audit` looks for.
pub const FILE_SUFFIX: &str = ".sim-regressions.jsonl";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub property: String,
    /// `id_of(property, replay)`; recomputed on every read.
    pub id: String,
    /// What the runner needs to rebuild the input exactly.
    pub replay: Value,
    /// The input as people read it.
    pub input: String,
    /// What went wrong when it was found.
    pub message: String,
    /// The property seed of the run that found it.
    pub seed: String,
}

/// The first 16 hex digits of `sha256(property + "\n" + canonical replay)`.
pub fn id_of(property: &str, replay: &Value) -> String {
    // serde_json's map is ordered by key, so this is the canonical form.
    let canonical = serde_json::to_string(replay).unwrap_or_default();
    sha256_hex(format!("{property}\n{canonical}").as_bytes())[..16].to_string()
}

/// Parses a regressions file. A bad line, a wrong id, or a duplicate is an
/// error, because a run can only replay what it can read.
pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    let mut ids = BTreeSet::new();
    for (n, raw) in text.lines().enumerate() {
        if raw.trim().is_empty() {
            continue;
        }
        let at = |e: String| format!("regressions line {}: {e}", n + 1);
        if raw.len() > MAX_LINE_BYTES {
            return Err(at(format!("over {MAX_LINE_BYTES} bytes")));
        }
        let e: Entry = serde_json::from_str(raw).map_err(|e| at(e.to_string()))?;
        check_name(&e.property).map_err(at)?;
        check_id(&e.id).map_err(at)?;
        if e.id != id_of(&e.property, &e.replay) {
            return Err(at(format!("id {} does not match its replay data", e.id)));
        }
        if !ids.insert(e.id.clone()) {
            return Err(at(format!("id {} appears twice", e.id)));
        }
        if out.len() >= MAX_REGRESSIONS {
            return Err(format!("more than {MAX_REGRESSIONS} regressions"));
        }
        out.push(e);
    }
    Ok(out)
}

/// The failures in a report as new entries, leaving out ones already kept.
pub fn new_entries(report: &Report, kept: &[Entry]) -> Vec<Entry> {
    let mut seen: BTreeSet<String> = kept.iter().map(|e| e.id.clone()).collect();
    let mut out = Vec::new();
    for p in &report.properties {
        for f in &p.failures {
            let id = id_of(&p.name, &f.replay);
            if seen.insert(id.clone()) {
                out.push(Entry {
                    property: p.name.clone(),
                    id,
                    replay: f.replay.clone(),
                    input: f.input.clone(),
                    message: f.message.clone(),
                    seed: f.seed.clone(),
                });
            }
        }
    }
    out
}

/// One line of a regressions file, with its newline.
pub fn render(entry: &Entry) -> String {
    let mut s = serde_json::to_string(entry).unwrap_or_default();
    s.push('\n');
    s
}

/// The ids kept at the base that the head no longer has.
pub fn removed(base: &[Entry], head: &[Entry]) -> Vec<String> {
    let now: BTreeSet<&str> = head.iter().map(|e| e.id.as_str()).collect();
    base.iter()
        .filter(|e| !now.contains(e.id.as_str()))
        .map(|e| format!("{} ({}: {})", e.id, e.property, e.input))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(property: &str, tape: &str) -> Entry {
        let replay = json!({ "tape": tape });
        Entry {
            property: property.into(),
            id: id_of(property, &replay),
            replay,
            input: tape.into(),
            message: "boom".into(),
            seed: "7".into(),
        }
    }

    #[test]
    fn a_file_round_trips_and_ids_are_checked() {
        let a = entry("p", "1,2");
        let b = entry("p", "3");
        let text = format!("{}\n{}", render(&a), render(&b));
        assert_eq!(parse(&text).unwrap(), vec![a.clone(), b.clone()]);
        let forged = render(&a).replace("1,2", "9,9");
        assert!(parse(&forged).unwrap_err().contains("does not match"));
        let twice = format!("{}{}", render(&a), render(&a));
        assert!(parse(&twice).unwrap_err().contains("twice"));
        assert!(parse(&render(&a).replace("\"seed\"", "\"extra\":1,\"seed\"")).is_err());
    }

    #[test]
    fn removing_an_entry_is_noticed() {
        let (a, b) = (entry("p", "1"), entry("q", "1"));
        assert!(removed(&[a.clone(), b.clone()], &[b.clone(), a.clone()]).is_empty());
        let gone = removed(&[a.clone(), b.clone()], std::slice::from_ref(&b));
        assert_eq!(gone.len(), 1);
        assert!(gone[0].starts_with(&a.id));
    }
}
