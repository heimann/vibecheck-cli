//! Contract evidence records (`vibecheck/evidence/v1`) committed at the head
//! under `.vibecheck/evidence/<claim>/<record sha256>/`: the test records
//! verify writes, and the review, simulation, runtime, comparison and proof
//! records other tools add. Each is checked with the core's own checker, the
//! one the gate uses, and counts for a run only when it was made on that
//! run's exact code for that run's exact claim definition and dependencies.
//!
//! Records `vibecheck evidence retire` moved to `.vibecheck/retired/` are
//! read by the gate's rule: only one that checks out and says broken still
//! counts (as broken); nothing else about a retired record counts, and each
//! is listed with its reason. A live record that does not check out keeps a
//! run from counting as shown unless what it says it is about (read without
//! checking) is a claim defined at that run's code with another wording or
//! other dependencies, since then it could not count there anyway.

use std::collections::BTreeMap;

use serde_json::Value;
use vibecheck_core::bundle::Attestation;
use vibecheck_core::claims::{TreeEntry, CLAIMS_FILE};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::evidence::{
    self, Outcome, RawRecord, Valid, RECORD_FILE, RETIRED_DIR, RETIRED_FILE,
};
use vibecheck_core::keys::{decode_public_key, verify, Trust, TrustedKey};
use vibecheck_core::limits::{
    MAX_LOGS_PER_RECORD, MAX_LOG_BYTES, MAX_RECORD_BYTES, MAX_TEXT_BYTES,
};
use vibecheck_core::receipt::RECEIPT_FILE;

use vibecheck_gate_core::graph::{evaluate_old_cases, ClaimView};
use vibecheck_gate_core::load::OldCase;

use crate::git::Repo;
use crate::limits::MAX_RECORDS;

pub const EVIDENCE_DIR: &str = ".vibecheck/evidence";

/// One record directory as found at the head, and what checking it showed.
pub struct Record {
    /// `.vibecheck/evidence/<claim>/<sha>`, or `.vibecheck/retired/<claim>/<sha>`.
    pub found_at: String,
    /// For a retired record, its `retired.txt` (`None` inside when there is none).
    pub retired: Option<Option<String>>,
    /// What a record that does not check out says it is about, read without
    /// checking: (claim id, claim_sha256, deps_sha256). Never trusted for
    /// anything but setting aside a record that could not count anyway.
    pub loose: Option<(String, String, String)>,
    pub sha256: String,
    pub bytes: Vec<u8>,
    /// The logs the record lists, by their path relative to it. Only those.
    pub logs: BTreeMap<String, Vec<u8>>,
    pub receipt: Option<Vec<u8>>,
    /// The producer's key id, as the record's signature names it.
    pub key_id: Option<String>,
    pub verdict: Result<Valid, String>,
}

impl Record {
    /// The record checks out (retired or not).
    pub fn valid(&self) -> Option<&Valid> {
        self.verdict.as_ref().ok()
    }

    /// The record counts for its claim: it checks out and is live, or it is
    /// retired and says broken, so retiring never clears a broken claim.
    pub fn counts(&self) -> Option<&Valid> {
        self.valid()
            .filter(|v| self.retired.is_none() || v.outcome == Outcome::Broken)
    }

    /// A live record that does not check out: it might say broken.
    pub fn unchecked(&self) -> bool {
        self.retired.is_none() && self.verdict.is_err()
    }

    /// Each retirement in plain words; loud when the record said broken or
    /// cannot be checked (the gate's wording).
    pub fn retired_line(&self) -> Option<String> {
        let reason = self.retired.as_ref()?;
        let reason = reason.as_deref().unwrap_or("no reason given");
        let was = format!("{EVIDENCE_DIR}{}", &self.found_at[RETIRED_DIR.len()..]);
        Some(match &self.verdict {
            Ok(v) if v.outcome == Outcome::Broken => format!(
                "LOUD: evidence {was} that says broken was retired (\"{reason}\"); it still counts as broken until the code it depends on changes"
            ),
            Ok(v) => format!(
                "evidence {was} that says {} was retired (\"{reason}\"); it no longer counts",
                v.outcome.as_str()
            ),
            Err(why) => format!(
                "LOUD: evidence {was} that cannot be checked ({why}) was retired (\"{reason}\"); it might have said broken, and nothing reads it now"
            ),
        })
    }
}

pub fn collect(
    repo: &Repo,
    head: &str,
    producers: &Trust,
    ledger_keys: &[TrustedKey],
) -> Result<Vec<Record>, String> {
    let mut out = Vec::new();
    for (root, retired) in [(EVIDENCE_DIR, false), (RETIRED_DIR, true)] {
        let prefix = format!("{root}/");
        let mut dirs: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut stray = Vec::new();
        for (blob, path) in repo.list_files(head, root)? {
            let rest = &path[prefix.len().min(path.len())..];
            let mut parts = rest.splitn(3, '/');
            match (parts.next(), parts.next(), parts.next()) {
                (Some(claim), Some(sha), Some(file)) => {
                    dirs.entry(format!("{prefix}{claim}/{sha}"))
                        .or_default()
                        .insert(file.to_string(), blob);
                }
                _ => stray.push(path),
            }
        }
        if out.len() + dirs.len() > MAX_RECORDS {
            return Err(format!("more than {MAX_RECORDS} evidence records"));
        }
        // A stray file under retired/ is no record, so it can hide nothing.
        if !retired {
            for path in stray {
                out.push(unreadable(path, "not inside a record directory".into()));
            }
        }
        for (dir, mut blobs) in dirs {
            let reason = if retired {
                Some(match blobs.remove(RETIRED_FILE) {
                    Some(b) => {
                        let text = repo.blob(&b)?;
                        if text.len() > MAX_TEXT_BYTES {
                            return Err(format!(
                                "{dir}/{RETIRED_FILE} is larger than {MAX_TEXT_BYTES} bytes"
                            ));
                        }
                        Some(String::from_utf8_lossy(&text).trim().to_string())
                    }
                    None => None,
                })
            } else {
                None
            };
            if retired {
                own_files(repo, &mut blobs)?;
            }
            let mut r = match read(repo, &dir, &blobs) {
                Ok(raw) => check(dir, raw, producers, ledger_keys),
                Err(e) => unreadable(dir, e),
            };
            r.retired = reason;
            out.push(r);
        }
    }
    Ok(out)
}

/// A retired record's own files: its record, receipt and the logs it lists.
/// Anything else beside it is left out, so adding a file cannot make a
/// retired broken record unreadable and stop it counting.
fn own_files(repo: &Repo, blobs: &mut BTreeMap<String, String>) -> Result<(), String> {
    let Some(record) = blobs.get(RECORD_FILE) else {
        return Ok(());
    };
    let bytes = repo.blob(record)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Ok(()); // read() refuses it
    }
    let value: Value = serde_json::from_slice(&bytes).unwrap_or_default();
    let mut own = vec![RECORD_FILE.to_string(), RECEIPT_FILE.to_string()];
    for log in value["logs"].as_array().into_iter().flatten() {
        own.push(log["path"].as_str().unwrap_or_default().to_string());
    }
    blobs.retain(|rel, _| own.contains(rel));
    Ok(())
}

fn unreadable(found_at: String, why: String) -> Record {
    Record {
        found_at,
        retired: None,
        loose: None,
        sha256: String::new(),
        bytes: Vec::new(),
        logs: BTreeMap::new(),
        receipt: None,
        key_id: None,
        verdict: Err(why),
    }
}

fn read(repo: &Repo, dir: &str, blobs: &BTreeMap<String, String>) -> Result<RawRecord, String> {
    let record = blobs.get(RECORD_FILE).ok_or("no record.json")?;
    if blobs.len() > MAX_LOGS_PER_RECORD + 2 {
        return Err("more files than a record has logs".into());
    }
    let bytes = repo.blob(record)?;
    if bytes.len() as u64 > MAX_RECORD_BYTES {
        return Err(format!("record is larger than {MAX_RECORD_BYTES} bytes"));
    }
    let mut logs = BTreeMap::new();
    let mut receipt = None;
    for (rel, blob) in blobs.iter().filter(|(rel, _)| *rel != RECORD_FILE) {
        let data = repo.blob(blob)?;
        if data.len() as u64 > MAX_LOG_BYTES {
            return Err(format!("{rel} is larger than {MAX_LOG_BYTES} bytes"));
        }
        if rel == RECEIPT_FILE {
            receipt = Some(data);
        } else {
            logs.insert(rel.clone(), data);
        }
    }
    Ok(RawRecord {
        origin: format!("{dir}/{RECORD_FILE}"),
        bytes,
        logs,
        receipt,
    })
}

fn check(
    found_at: String,
    raw: RawRecord,
    producers: &Trust,
    ledger_keys: &[TrustedKey],
) -> Record {
    let parsed: Option<Value> = serde_json::from_slice(&raw.bytes).ok();
    let key_id = parsed
        .as_ref()
        .and_then(|v| v["signature"]["key_id"].as_str())
        .map(str::to_string);
    let listed: Vec<String> = parsed
        .as_ref()
        .and_then(|v| v["logs"].as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|l| l["path"].as_str().map(str::to_string))
        .collect();
    let mut verdict = evidence::check(&raw, ledger_keys);
    if let (Ok(_), Some(v)) = (&verdict, &parsed) {
        if let Err(e) = runtime_sources(v, &raw.logs) {
            verdict = Err(e);
        }
    }
    if verdict.is_ok() && producers.strict() {
        let pinned = key_id
            .as_deref()
            .is_some_and(|k| producers.listed.iter().flatten().any(|t| t.key_id == k));
        if !pinned {
            verdict = Err("signed by a producer key that was not pinned".into());
        }
    }
    let logs = raw
        .logs
        .into_iter()
        .filter(|(p, _)| listed.contains(p))
        .collect();
    let loose = match (&verdict, &parsed) {
        (Err(_), Some(v)) => {
            let s = |p: &str| v.pointer(p).and_then(Value::as_str).map(str::to_string);
            match (
                s("/claim/id"),
                s("/claim/claim_sha256"),
                s("/subject/deps_sha256"),
            ) {
                (Some(a), Some(b), Some(c)) => Some((a, b, c)),
                _ => None,
            }
        }
        _ => None,
    };
    Record {
        found_at,
        retired: None,
        loose,
        sha256: sha256_hex(&raw.bytes),
        bytes: raw.bytes,
        logs,
        receipt: raw.receipt,
        key_id,
        verdict,
    }
}

/// The core checker leaves the app's own signatures on a runtime record's
/// sources to `vibecheck evidence add`. A pack is read by people who never
/// ran that, so each source must carry a valid app signature by the key it
/// names. That the key is the one the repo lists for the environment is not
/// checked here, and the report says so.
fn runtime_sources(v: &Value, logs: &BTreeMap<String, Vec<u8>>) -> Result<(), String> {
    if v["kind"] != "runtime" {
        return Ok(());
    }
    for s in v["body"]["sources"].as_array().into_iter().flatten() {
        let path = s["log_path"].as_str().unwrap_or_default();
        let bytes = logs
            .get(path)
            .ok_or_else(|| format!("runtime source {path} is missing"))?;
        let env: Value = serde_json::from_slice(bytes)
            .map_err(|_| format!("runtime source {path} is not the app's signed file"))?;
        let (Some(payload), Some(public), Some(sig)) = (
            env["payload"].as_str(),
            env["public_key"].as_str(),
            env["sig"].as_str(),
        ) else {
            return Err(format!(
                "runtime source {path} is not the app's signed file"
            ));
        };
        let key = decode_public_key(public)?;
        if env["alg"] != "ed25519"
            || env["key_id"] != key.key_id.as_str()
            || s["key_id"] != key.key_id.as_str()
        {
            return Err(format!(
                "runtime source {path} names a different key than it carries"
            ));
        }
        verify(&key.key, payload.as_bytes(), sig)
            .map_err(|_| format!("runtime source {path}: the app's signature does not match"))?;
    }
    Ok(())
}

/// The pack reads claims with the gate's own rule, under the loosest trust
/// (trust is shown beside every record instead) and the strictest reuse:
/// holding evidence counts only on the run's exact code.
const POLICY: &[u8] =
    b"version = 0\nserial = 0\ntrust = \"self-signed\"\nreuse_evidence = \"tree\"\n";

/// Every claim's state at one counted run's code, by the gate's claim graph.
pub struct RunClaims {
    pub views: Vec<ClaimView>,
    pub old_cases_only: Vec<String>,
    /// The canonical definition of each claim at the run's code, by claim_sha256.
    pub definitions: BTreeMap<String, Value>,
    /// Live records that do not check out and might be about this code
    /// (`found_at`): any of them might say broken, so the run is not shown.
    pub blocking: Vec<String>,
}

impl RunClaims {
    fn state(&self, id: &str) -> Option<&str> {
        self.views
            .iter()
            .find(|v| v.id == id)
            .map(|v| v.state.as_str())
    }

    /// Kept claims that held only for their old cases and that no other
    /// evidence at this code clears.
    pub fn still_old_cases_only(&self) -> Vec<&str> {
        self.old_cases_only
            .iter()
            .filter(|id| self.state(id) != Some("holds"))
            .map(String::as_str)
            .collect()
    }

    /// Kept claims that held only for their old cases but that other
    /// evidence at this code clears, such as a review.
    pub fn cleared(&self) -> Vec<&str> {
        self.old_cases_only
            .iter()
            .filter(|id| self.state(id) == Some("holds"))
            .map(String::as_str)
            .collect()
    }

    /// Claims a valid record says do not hold at this code.
    pub fn broken(&self) -> Vec<&str> {
        self.views
            .iter()
            .filter(|v| v.state == "broken")
            .map(|v| v.id.as_str())
            .collect()
    }
}

pub fn evaluate(repo: &Repo, run: &Attestation, records: &[Record]) -> Result<RunClaims, String> {
    let policy = vibecheck_gate_core::policy::parse(POLICY)?;
    let commit = &run.subject.head_commit;
    let files: Vec<TreeEntry> = repo
        .entries(commit)?
        .into_iter()
        .filter(|(_, _, path)| !path.starts_with(".vibecheck/"))
        .map(|(mode, oid, path)| TreeEntry { mode, oid, path })
        .collect();
    let claims = match files.iter().find(|e| e.path == CLAIMS_FILE) {
        Some(e) => vibecheck_gate_core::claims::parse(&repo.blob(&e.oid)?)?,
        None => Vec::new(),
    };
    let mut definitions = BTreeMap::new();
    for c in &claims {
        let value = serde_json::to_value(&c.def).map_err(|e| e.to_string())?;
        definitions.insert(c.claim_sha256.clone(), value);
    }
    let valid: Vec<Valid> = records.iter().filter_map(|r| r.counts().cloned()).collect();
    // The run's own flags, as `load::old_cases` builds them from a bundle:
    // fresh evidence against this base, or a review in a touched file, clears one.
    let flags: Vec<OldCase> = run
        .claims
        .iter()
        .flat_map(|c| c.kept.iter().filter(|k| k.old_cases_only(c)))
        .map(|k| OldCase {
            id: k.id.clone(),
            base_commit: run.subject.base_commit.clone(),
            touched: k.touched.clone(),
        })
        .collect();
    let old_cases_only: Vec<String> = flags.iter().map(|f| f.id.clone()).collect();
    let (_, views) = evaluate_old_cases(
        &policy,
        &claims,
        &files,
        &run.subject.tree_hash,
        &valid,
        &flags,
    );
    let blocking = blocking(run, records);
    Ok(RunClaims {
        views,
        old_cases_only,
        definitions,
        blocking,
    })
}

/// Live records that do not check out and might count at this run's code.
/// As the gate sets them aside, a record that cannot be checked but names a
/// claim defined at this code with another wording or other dependencies
/// could not count here, so it does not block. One naming a claim not
/// defined here, or this wording at these dependencies, does.
fn blocking(run: &Attestation, records: &[Record]) -> Vec<String> {
    let here: Vec<(&str, &str, &str)> = run
        .claims
        .iter()
        .flat_map(|c| {
            c.new
                .iter()
                .map(|n| {
                    (
                        n.id.as_str(),
                        n.claim_sha256.as_str(),
                        n.deps_sha256.as_str(),
                    )
                })
                .chain(c.kept.iter().map(|k| {
                    (
                        k.id.as_str(),
                        k.claim_sha256.as_str(),
                        k.deps_sha256.as_str(),
                    )
                }))
        })
        .collect();
    records
        .iter()
        .filter(|r| r.unchecked())
        .filter(|r| {
            !r.loose.as_ref().is_some_and(|(id, claim, deps)| {
                here.iter()
                    .find(|(i, _, _)| i == id)
                    .is_some_and(|(_, c, d)| c != claim || d != deps)
            })
        })
        .map(|r| r.found_at.clone())
        .collect()
}
