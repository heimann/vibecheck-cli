//! Gathering facts: claims, evidence and run bundles from a commit's tree,
//! and evidence handed to the gate directly.

use std::cell::RefCell;
use std::collections::BTreeMap;

use serde_json::Value;
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::Trust as BundleTrust;
use vibecheck_core::validate::check_bundle;

use crate::claims::{self, Defined, CLAIMS_FILE};
use crate::evidence::{
    check, safe_relative, Outcome, RawRecord, Valid, RECORD_FILE, RETIRED_DIR, RETIRED_FILE,
};
use vibecheck_core::receipt::RECEIPT_FILE;

pub const EVIDENCE_DIR: &str = ".vibecheck/evidence";
use crate::limits::{
    MAX_BUNDLES, MAX_CLAIMS_BYTES, MAX_LOGS_PER_RECORD, MAX_LOG_BYTES, MAX_RECORDS,
    MAX_RECORD_BYTES, MAX_TEXT_BYTES, MAX_TREE_FILES,
};
use crate::policy::Policy;
use crate::state::EVIDENCE;
use crate::traits::{Entry, Fallible, Repo, Store};

/// Everything the gate reads at one commit.
pub struct Snapshot {
    pub commit: String,
    pub tree: String,
    pub files: Vec<Entry>,
}

pub fn snapshot(repo: &dyn Repo, commit: &str) -> Fallible<Snapshot> {
    let files = repo.files(commit)?;
    if files.len() > MAX_TREE_FILES {
        return Err(format!("{commit} has more than {MAX_TREE_FILES} files"));
    }
    Ok(Snapshot {
        commit: commit.to_string(),
        tree: repo.attested_tree(commit)?,
        files,
    })
}

impl Snapshot {
    pub fn get(&self, path: &str) -> Option<&Entry> {
        self.files
            .binary_search_by(|e| e.path.as_str().cmp(path))
            .ok()
            .map(|i| &self.files[i])
    }

    /// Files outside `.vibecheck/`, the ones claims depend on.
    pub fn code(&self) -> Vec<Entry> {
        self.files
            .iter()
            .filter(|e| !e.path.starts_with(".vibecheck/"))
            .cloned()
            .collect()
    }
}

/// `claims.toml` at this commit; `Ok(None)` when it has none.
pub fn claims_at(repo: &dyn Repo, snap: &Snapshot) -> Result<Option<Vec<Defined>>, String> {
    claims_file_at(repo, snap, CLAIMS_FILE)
}

/// A claims file at this commit, by its path from the repo root, such as
/// `examples/health/claims.toml`; `Ok(None)` when it has none.
pub fn claims_file_at(
    repo: &dyn Repo,
    snap: &Snapshot,
    file: &str,
) -> Result<Option<Vec<Defined>>, String> {
    let Some(entry) = snap.get(file) else {
        return Ok(None);
    };
    let bytes = repo.blob(&entry.oid, MAX_CLAIMS_BYTES)?;
    claims::parse(&bytes).map(Some)
}

/// Records found, checked, and the ones that failed their own checks.
#[derive(Default)]
pub struct Found {
    pub valid: Vec<Valid>,
    /// (where, why): evidence that did not check out, counted as "can't tell".
    pub cant_tell: Vec<(String, String)>,
    /// (where, why): evidence that did not check out but says it was made
    /// for another wording of its claim or other versions of the files it
    /// depends on, so it could not count for this code even if it checked out.
    pub out_of_date: Vec<(String, String)>,
    /// Records `vibecheck evidence retire` moved out of the evidence folder.
    pub retired: Vec<Retired>,
    /// What each record that did not check out says it is about, read
    /// without checking, by where it is.
    loose: BTreeMap<String, Loose>,
}

/// A retired record. Only one that checks out and says broken still
/// counts (as broken, in `valid`); nothing else about it counts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Retired {
    /// Where it lived: `.vibecheck/evidence/<claim>/<sha>`.
    pub was: String,
    /// Its `retired.txt`; `None` when there is none.
    pub reason: Option<String>,
    /// What it says when it checks out, or why it cannot be checked.
    pub says: Result<Outcome, String>,
}

impl Retired {
    /// Each retirement, in plain words; loud when the record said broken or
    /// cannot be checked.
    pub fn line(&self) -> String {
        let reason = self.reason.as_deref().unwrap_or("no reason given");
        match &self.says {
            Ok(Outcome::Broken) => format!(
                "LOUD: evidence {} that says broken was retired (\"{reason}\"); it still counts as \
                 broken until the code it depends on changes",
                self.was
            ),
            Ok(o) => format!(
                "evidence {} that says {} was retired (\"{reason}\"); it no longer counts",
                self.was,
                o.as_str()
            ),
            Err(why) => format!(
                "LOUD: evidence {} that cannot be checked ({why}) was retired (\"{reason}\"); it \
                 might have said broken, and nothing reads it now",
                self.was
            ),
        }
    }
}

/// What an unchecked record says it is about. Never trusted for anything
/// but setting aside a record that could not count anyway.
struct Loose {
    claim_id: String,
    claim_sha256: String,
    deps_sha256: String,
}

fn loose(bytes: &[u8]) -> Option<Loose> {
    let v: Value = serde_json::from_slice(bytes).ok()?;
    let s = |p: &str| v.pointer(p).and_then(Value::as_str).map(str::to_string);
    Some(Loose {
        claim_id: s("/claim/id")?,
        claim_sha256: s("/claim/claim_sha256")?,
        deps_sha256: s("/subject/deps_sha256")?,
    })
}

/// Results of checking records, keyed by their bytes, logs and the pinned
/// ledger keys, so a long-running caller checks each record once.
#[derive(Default)]
pub struct Cache(RefCell<BTreeMap<String, Result<Valid, String>>>);

impl Cache {
    fn check(&self, raw: &RawRecord, policy: &Policy) -> Result<Valid, String> {
        let mut key = sha256_hex(&raw.bytes);
        for (path, log) in &raw.logs {
            key.push_str(&format!(" {path} {}", sha256_hex(log)));
        }
        if let Some(r) = &raw.receipt {
            key.push_str(&format!(" receipt {}", sha256_hex(r)));
        }
        for k in &policy.ledger_keys {
            key.push_str(&format!(" {}", k.key_id));
        }
        let key = sha256_hex(key.as_bytes());
        if let Some(hit) = self.0.borrow().get(&key) {
            return hit.clone().map(|v| Valid {
                origin: raw.origin.clone(),
                ..v
            });
        }
        let result = check(raw, &policy.ledger_keys);
        let mut map = self.0.borrow_mut();
        if map.len() >= MAX_RECORDS {
            map.clear();
        }
        map.insert(key, result.clone());
        result
    }
}

impl Found {
    fn take(&mut self, raw: RawRecord, dir_name: &str, policy: &Policy, cache: &Cache) {
        match cache.check(&raw, policy) {
            Ok(v) if v.record_sha256 == dir_name => self.valid.push(v),
            Ok(_) => self.cant_tell.push((
                raw.origin,
                "its directory is not named after its hash".to_string(),
            )),
            Err(e) => {
                if let Some(l) = loose(&raw.bytes) {
                    self.loose.insert(raw.origin.clone(), l);
                }
                self.cant_tell.push((raw.origin, e));
            }
        }
    }

    /// Moves to `out_of_date` each record that cannot be checked but names
    /// a claim defined here with another wording or other dependencies.
    /// Even if it checked out and said broken it would not count for this
    /// code, so it does not block. A record naming a claim not defined
    /// here, or this wording at these dependencies, stays "can't tell".
    pub fn set_aside_out_of_date(&mut self, claims: &[Defined], files: &[Entry]) {
        let differs = |l: &Loose| {
            claims
                .iter()
                .find(|c| c.id() == l.claim_id)
                .is_some_and(|c| {
                    c.claim_sha256 != l.claim_sha256 || c.deps_sha256(files) != l.deps_sha256
                })
        };
        let (aside, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.cant_tell)
            .into_iter()
            .partition(|(o, _)| self.loose.get(o).is_some_and(differs));
        self.cant_tell = keep;
        self.out_of_date.extend(aside);
    }
}

/// Records committed in the tree: `.vibecheck/evidence/<claim>/<sha>/record.json`,
/// each with its logs beside it, and the retired ones under
/// `.vibecheck/retired/`.
pub fn repo_records(
    repo: &dyn Repo,
    snap: &Snapshot,
    policy: &Policy,
    cache: &Cache,
    found: &mut Found,
) -> Fallible<()> {
    for (dir, entries) in record_dirs(snap, EVIDENCE_DIR, found)? {
        let raw = match read_repo_dir(repo, &dir, &entries) {
            Ok(raw) => raw,
            Err(e) => {
                found.cant_tell.push((dir, e));
                continue;
            }
        };
        let name = dir.rsplit('/').next().unwrap_or_default().to_string();
        found.take(raw, &name, policy, cache);
    }
    retired_records(repo, snap, policy, cache, found)
}

/// Each `<root>/<claim>/<sha>` directory and its files.
fn record_dirs<'a>(
    snap: &'a Snapshot,
    root: &str,
    found: &mut Found,
) -> Fallible<BTreeMap<String, Vec<&'a Entry>>> {
    let prefix = format!("{root}/");
    let mut dirs: BTreeMap<String, Vec<&Entry>> = BTreeMap::new();
    for e in snap.files.iter().filter(|e| e.path.starts_with(&prefix)) {
        let rest = &e.path[prefix.len()..];
        let mut parts = rest.splitn(3, '/');
        let (Some(claim), Some(sha), Some(_)) = (parts.next(), parts.next(), parts.next()) else {
            found
                .cant_tell
                .push((e.path.clone(), "not inside a record directory".into()));
            continue;
        };
        dirs.entry(format!("{prefix}{claim}/{sha}"))
            .or_default()
            .push(e);
    }
    if dirs.len() > MAX_RECORDS {
        return Err(format!("more than {MAX_RECORDS} records under {root}"));
    }
    Ok(dirs)
}

/// A retired record's own files: its record, receipt and the logs it lists.
/// Anything else beside it is left out, so adding a file cannot make a
/// retired broken record unreadable and stop it counting.
fn record_files<'a>(
    repo: &dyn Repo,
    dir: &str,
    entries: Vec<&'a Entry>,
    reason_path: &str,
) -> Fallible<Vec<&'a Entry>> {
    let record_path = format!("{dir}/{RECORD_FILE}");
    let Some(record) = entries.iter().find(|e| e.path == record_path) else {
        return Ok(entries);
    };
    let value: Value =
        serde_json::from_slice(&repo.blob(&record.oid, MAX_RECORD_BYTES)?).unwrap_or_default();
    let mut own: Vec<String> = vec![record_path, format!("{dir}/{RECEIPT_FILE}")];
    for log in value["logs"].as_array().into_iter().flatten() {
        own.push(format!(
            "{dir}/{}",
            log["path"].as_str().unwrap_or_default()
        ));
    }
    Ok(entries
        .into_iter()
        .filter(|e| e.path != reason_path && own.contains(&e.path))
        .collect())
}

/// Retired records. One that checks out and says broken keeps counting as
/// broken, so retiring it never clears the claim; nothing else counts.
fn retired_records(
    repo: &dyn Repo,
    snap: &Snapshot,
    policy: &Policy,
    cache: &Cache,
    found: &mut Found,
) -> Fallible<()> {
    for (dir, entries) in record_dirs(snap, RETIRED_DIR, found)? {
        let reason_path = format!("{dir}/{RETIRED_FILE}");
        let reason = match entries.iter().find(|e| e.path == reason_path) {
            Some(e) => Some(
                String::from_utf8_lossy(&repo.blob(&e.oid, MAX_TEXT_BYTES as u64)?)
                    .trim()
                    .to_string(),
            ),
            None => None,
        };
        let rest = record_files(repo, &dir, entries, &reason_path)?;
        let name = dir.rsplit('/').next().unwrap_or_default();
        let says = read_repo_dir(repo, &dir, &rest).and_then(|raw| {
            let v = cache.check(&raw, policy)?;
            let counts = vibecheck_core::evidence::retired_counts(&v, name)?;
            let outcome = v.outcome;
            if counts {
                found.valid.push(v);
            }
            Ok(outcome)
        });
        found.retired.push(Retired {
            was: format!("{EVIDENCE_DIR}{}", &dir[RETIRED_DIR.len()..]),
            reason,
            says,
        });
    }
    Ok(())
}

fn read_repo_dir(repo: &dyn Repo, dir: &str, entries: &[&Entry]) -> Fallible<RawRecord> {
    let record_path = format!("{dir}/{RECORD_FILE}");
    let record = entries
        .iter()
        .find(|e| e.path == record_path)
        .ok_or("no record.json")?;
    let bytes = repo.blob(&record.oid, MAX_RECORD_BYTES)?;
    if entries.len() > MAX_LOGS_PER_RECORD + 1 {
        return Err("more files than a record has logs".into());
    }
    let mut logs = BTreeMap::new();
    let mut receipt = None;
    for e in entries.iter().filter(|e| e.path != record_path) {
        let rel = e.path[dir.len() + 1..].to_string();
        let blob = repo.blob(&e.oid, MAX_LOG_BYTES)?;
        if rel == RECEIPT_FILE {
            receipt = Some(blob);
        } else {
            logs.insert(rel, blob);
        }
    }
    Ok(RawRecord {
        origin: format!("{dir}/{RECORD_FILE}"),
        bytes,
        logs,
        receipt,
    })
}

/// Where the store keeps a record and its logs. Logs are stored as
/// `log-<n>`, the n-th entry of the record's `logs`.
pub fn store_dir(claim: &str, record_sha256: &str) -> String {
    format!("{EVIDENCE}/{claim}/{record_sha256}")
}

pub fn store_records(
    store: &dyn Store,
    policy: &Policy,
    cache: &Cache,
    found: &mut Found,
) -> Fallible<()> {
    let mut count = 0usize;
    for claim in store.list(EVIDENCE)? {
        for sha in store.list(&format!("{EVIDENCE}/{claim}"))? {
            count += 1;
            if count > MAX_RECORDS {
                return Err(format!("more than {MAX_RECORDS} records in the gate"));
            }
            let dir = store_dir(&claim, &sha);
            match read_store_dir(store, &dir) {
                Ok(raw) => found.take(raw, &sha, policy, cache),
                Err(e) => found.cant_tell.push((format!("gate:{dir}"), e)),
            }
        }
    }
    Ok(())
}

fn read_store_dir(store: &dyn Store, dir: &str) -> Fallible<RawRecord> {
    let bytes = store
        .read(&format!("{dir}/{RECORD_FILE}"), MAX_RECORD_BYTES)?
        .ok_or("no record.json")?;
    let logs = log_paths(&bytes)?;
    let mut map = BTreeMap::new();
    for (i, path) in logs.into_iter().enumerate() {
        let log = store
            .read(&format!("{dir}/log-{i}"), MAX_LOG_BYTES)?
            .ok_or_else(|| format!("log {path} is missing"))?;
        map.insert(path, log);
    }
    Ok(RawRecord {
        origin: format!("gate:{dir}"),
        bytes,
        logs: map,
        receipt: store.read(&format!("{dir}/{RECEIPT_FILE}"), MAX_RECORD_BYTES)?,
    })
}

/// The log paths a record lists, read loosely; `check` reads it strictly.
pub fn log_paths(bytes: &[u8]) -> Fallible<Vec<String>> {
    let v: Value = serde_json::from_slice(bytes).map_err(|e| format!("not JSON: {e}"))?;
    let logs = v["logs"].as_array().ok_or("no logs list")?;
    if logs.len() > MAX_LOGS_PER_RECORD {
        return Err("too many logs".into());
    }
    logs.iter()
        .map(|l| match l["path"].as_str() {
            Some(p) if safe_relative(p) => Ok(p.to_string()),
            _ => Err("a log path is missing or not allowed".to_string()),
        })
        .collect()
}

/// A valid, passing run bundle for exactly this tree, committed under
/// `.vibecheck/out/<dir>/attestation.json` with its logs beside it.
/// On success, the claims any valid bundle says hold only for their old
/// cases: the change touched code they depend on and only their existing
/// test ran, so test evidence says nothing about the change for them.
pub fn bundle_ok(repo: &dyn Repo, snap: &Snapshot, policy: &Policy) -> Result<Vec<String>, String> {
    let mut ids: Vec<String> = Vec::new();
    for b in passing_bundles(repo, snap, policy)? {
        for id in b
            .claims
            .as_ref()
            .map(|c| c.old_cases_only())
            .unwrap_or_default()
        {
            if !ids.iter().any(|i| i == id) {
                ids.push(id.to_string());
            }
        }
    }
    Ok(ids)
}

/// A claim a passing run bundle for this tree says held only for its old
/// cases: the base that run compared against, and the touched files it lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldCase {
    pub id: String,
    pub base_commit: String,
    pub touched: Vec<String>,
}

/// Every old-cases flag in every valid passing bundle for this tree; none
/// when there is no such bundle.
pub fn old_cases(repo: &dyn Repo, snap: &Snapshot, policy: &Policy) -> Vec<OldCase> {
    let mut out = Vec::new();
    for b in passing_bundles(repo, snap, policy).unwrap_or_default() {
        let Some(c) = &b.claims else { continue };
        for k in c.kept.iter().filter(|k| k.old_cases_only(c)) {
            out.push(OldCase {
                id: k.id.clone(),
                base_commit: b.subject.base_commit.clone(),
                touched: k.touched.clone(),
            });
        }
    }
    out
}

/// Every valid, passing run bundle for exactly this tree, as checked; an
/// error when there is none.
pub fn passing_bundles(
    repo: &dyn Repo,
    snap: &Snapshot,
    policy: &Policy,
) -> Result<Vec<vibecheck_core::bundle::Attestation>, String> {
    let trust = BundleTrust {
        own: None,
        listed: (!policy.bundle_keys.is_empty()).then(|| policy.bundle_keys.clone()),
    };
    let bundles: Vec<&Entry> = snap
        .files
        .iter()
        .filter(|e| {
            let p: Vec<&str> = e.path.split('/').collect();
            p.len() == 4 && p[0] == ".vibecheck" && p[1] == "out" && p[3] == "attestation.json"
        })
        .collect();
    if bundles.len() > MAX_BUNDLES {
        return Err(format!("more than {MAX_BUNDLES} run bundles"));
    }
    let mut why = Vec::new();
    let mut passing = Vec::new();
    for b in bundles {
        match one_bundle(repo, snap, b, &trust) {
            Ok(bundle) => passing.push(bundle),
            Err(e) => why.push(format!("{}: {e}", b.path)),
        }
    }
    if !passing.is_empty() {
        return Ok(passing);
    }
    if why.is_empty() {
        why.push("no run bundle is committed".to_string());
    }
    // Runs only of other code say nothing about this tree: it was not run,
    // which is not the same as a run that failed.
    if why
        .iter()
        .all(|w| w.ends_with(": it attests a different tree"))
    {
        return Err(format!(
            "no run bundle is committed for this tree, only for other code ({})",
            why.join("; ")
        ));
    }
    Err(format!(
        "no valid passing run bundle for this tree ({})",
        why.join("; ")
    ))
}

fn one_bundle(
    repo: &dyn Repo,
    snap: &Snapshot,
    b: &Entry,
    trust: &BundleTrust,
) -> Result<vibecheck_core::bundle::Attestation, String> {
    let bytes = repo.blob(&b.oid, vibecheck_core::limits::MAX_BUNDLE_BYTES)?;
    let bundle = check_bundle(&bytes, trust)?;
    if bundle.subject.tree_hash != snap.tree {
        return Err("it attests a different tree".into());
    }
    if bundle.result != vibecheck_core::bundle::Verdict::Pass {
        return Err("its result is fail".into());
    }
    let dir = b.path.trim_end_matches("attestation.json");
    for step in bundle.setup.iter().chain(bundle.checks.iter()) {
        let log = snap
            .get(&format!("{dir}{}", step.log_path))
            .ok_or_else(|| format!("log {} is not committed", step.log_path))?;
        let bytes = repo.blob(&log.oid, vibecheck_core::limits::MAX_LOG_READ_BYTES)?;
        if sha256_hex(&bytes) != step.log_sha256 {
            return Err(format!("log {} does not match its hash", step.log_path));
        }
    }
    Ok(bundle)
}
