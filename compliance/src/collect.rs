//! Finds every vibecheck bundle the repository holds, checks each one the way
//! `vibecheck validate` does, and works out what the evidence says about each
//! commit in the exported range.

use std::collections::{BTreeMap, BTreeSet};

use vibecheck_core::bundle::{Attestation, Verdict, BUNDLE_FILE};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::flow::results::RESULTS_REF_PREFIX;
use vibecheck_core::keys::{Signer, Trust, TrustedKey};
use vibecheck_core::receipt::{self, Receipt, RECEIPT_FILE};
use vibecheck_core::validate::{check_bundle, parse_strict};

use crate::git::{CommitInfo, Repo};
use crate::limits::{MAX_BUNDLES, MAX_COMMITS, MAX_PACK_BYTES, MAX_RECEIPT_VERSIONS};
use vibecheck_core::limits::{MAX_BUNDLE_BYTES, MAX_RECEIPT_BYTES};

/// Where committed bundles live at the head commit.
pub const OUT_DIR: &str = ".vibecheck/out";

/// A bundle and the files beside it, as found in the repository.
pub struct Found {
    /// `<rev>:<dir>`, such as `HEAD:.vibecheck/out/<commit>` or a results ref.
    pub source: String,
    pub bundle_bytes: Vec<u8>,
    /// Paths relative to the bundle's directory, such as `logs/tests.log`.
    pub files: BTreeMap<String, Vec<u8>>,
    /// Other `receipt.json` versions this directory held in the history,
    /// such as a re-run that could not run before a retry replaced it.
    pub earlier_receipts: Vec<Vec<u8>>,
}

/// One distinct bundle (by the SHA-256 of its bytes) and what checking it showed.
pub struct Evidence {
    pub sha256: String,
    pub sources: Vec<String>,
    pub bytes: Vec<u8>,
    /// Logs the bundle names, by `log_path`. Only those, so nothing else is exported.
    pub logs: BTreeMap<String, Vec<u8>>,
    pub verdict: Checked,
    /// `receipt.json` found beside the bundle, if any, and what checking it showed.
    pub receipt: Option<(Vec<u8>, Result<Receipt, String>)>,
    /// Every other receipt for this bundle that checks out, found anywhere,
    /// such as the ledger's earlier re-run attempts. Never the chosen one.
    pub attempts: Vec<FoundReceipt>,
}

impl Evidence {
    /// The outcome of a re-run by a pinned ledger: `agrees`, `disagrees` or
    /// `could_not_run`; `None` when no pinned ledger re-ran it.
    pub fn rerun_outcome(&self) -> Option<&str> {
        self.countersigned()
            .and_then(|r| r.rerun.as_ref())
            .map(|(outcome, _)| outcome.as_str())
    }

    /// Re-runs by a pinned ledger that could not run, other than the
    /// chosen receipt: attempts before the one that decided the run.
    pub fn failed_attempts(&self) -> usize {
        self.attempts
            .iter()
            .filter(|(_, r)| {
                r.as_ref().is_ok_and(|r| {
                    r.pinned && r.rerun.as_ref().is_some_and(|(o, _)| o == "could_not_run")
                })
            })
            .count()
    }

    /// Countersigned by a ledger key the exporter pinned.
    pub fn countersigned(&self) -> Option<&Receipt> {
        match &self.receipt {
            Some((_, Ok(r))) if r.pinned => Some(r),
            _ => None,
        }
    }
}

pub enum Checked {
    /// Authentic, logs match, and it attests a clean run.
    Accepted {
        bundle: Box<Attestation>,
        signer: Signer,
    },
    /// Not counted. `tree` is set when the bundle could still be read, so the
    /// report can show which code it claimed to cover.
    Rejected {
        reason: String,
        tree: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The latest accepted run on this exact code passed, and none failed.
    Verified,
    /// Accepted runs on this exact code disagree: some passed, some failed.
    Inconsistent,
    /// Every accepted run on this exact code failed.
    Failed,
    /// No accepted bundle covers this code.
    NoEvidence,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Status::Verified => "verified",
            Status::Inconsistent => "inconsistent",
            Status::Failed => "failed",
            Status::NoEvidence => "no-evidence",
        }
    }

    pub fn plain(self) -> &'static str {
        match self {
            Status::Verified => "checks passed on this exact code",
            Status::Inconsistent => {
                "runs on this exact code disagree (passed and failed): not counted as verified"
            }
            Status::Failed => "checks failed on this exact code",
            Status::NoEvidence => "no accepted evidence for this code",
        }
    }
}

pub struct CommitEvidence {
    pub info: CommitInfo,
    pub tree: String,
    /// The commit changes nothing but `.vibecheck/`: its code is its first parent's.
    pub records_only: bool,
    pub status: Status,
    /// Accepted bundles for this tree, oldest first, by `Evidence::sha256`.
    pub accepted: Vec<String>,
    /// Rejected bundles that claimed this tree.
    pub rejected: Vec<String>,
}

pub struct Collected {
    pub evidence: Vec<Evidence>,
    pub commits: Vec<CommitEvidence>,
    /// Contract evidence records (`.vibecheck/evidence/<claim>/<sha>/`) at
    /// the head, each checked with the core's checker.
    pub records: Vec<crate::records::Record>,
    /// Each counted run's claim states, by the run bundle's SHA-256.
    pub runs: BTreeMap<String, crate::records::RunClaims>,
}

pub fn collect(
    repo: &Repo,
    base: &str,
    head: &str,
    trust: &Trust,
    ledger_keys: &[TrustedKey],
) -> Result<Collected, String> {
    let mut found = committed_bundles(repo, head)?;
    found.extend(results_refs(repo)?);
    let mut evidence = check_all(found, trust, ledger_keys)?;
    attach_saved_receipts(repo, &mut evidence, ledger_keys)?;
    let ids = repo.range(base, head)?;
    if ids.len() > MAX_COMMITS {
        return Err(format!(
            "the range has {} commits; at most {MAX_COMMITS}",
            ids.len()
        ));
    }
    let mut commits: Vec<CommitEvidence> = Vec::with_capacity(ids.len());
    for id in &ids {
        let info = repo.commit_info(id)?;
        let tree = repo.attested_tree(id)?;
        let records_only = match info.parents.first() {
            Some(parent) => repo.attested_tree(parent)? == tree,
            None => false,
        };
        commits.push(judge(info, tree, records_only, &evidence));
    }
    let records = crate::records::collect(repo, head, trust, ledger_keys)?;
    let mut runs = BTreeMap::new();
    for e in &evidence {
        let Checked::Accepted { bundle, .. } = &e.verdict else {
            continue;
        };
        let counted = commits.iter().any(|c| c.accepted.contains(&e.sha256));
        if counted && bundle.claims.is_some() {
            runs.insert(
                e.sha256.clone(),
                crate::records::evaluate(repo, bundle, &records)?,
            );
        }
    }
    Ok(Collected {
        evidence,
        commits,
        records,
        runs,
    })
}

fn judge(info: CommitInfo, tree: String, records_only: bool, all: &[Evidence]) -> CommitEvidence {
    let mut runs: Vec<(&str, &str, Verdict)> = Vec::new();
    let mut rejected = Vec::new();
    for e in all {
        match &e.verdict {
            Checked::Accepted { bundle, .. } if bundle.subject.tree_hash == tree => {
                // A pinned ledger that re-ran this record and got a different
                // answer outweighs what the producer recorded.
                let result = if e.rerun_outcome() == Some("disagrees") {
                    Verdict::Fail
                } else {
                    bundle.result
                };
                runs.push((bundle.finished_at.as_str(), e.sha256.as_str(), result));
            }
            Checked::Rejected { tree: Some(t), .. } if *t == tree => {
                rejected.push(e.sha256.clone())
            }
            _ => {}
        }
    }
    runs.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let passed = runs.iter().any(|r| r.2 == Verdict::Pass);
    let failed = runs.iter().any(|r| r.2 == Verdict::Fail);
    let status = match (passed, failed) {
        (true, false) => Status::Verified,
        (true, true) => Status::Inconsistent,
        (false, true) => Status::Failed,
        (false, false) => Status::NoEvidence,
    };
    CommitEvidence {
        info,
        tree,
        records_only,
        status,
        accepted: runs.iter().map(|r| r.1.to_string()).collect(),
        rejected,
    }
}

/// `.vibecheck/out/<dir>/attestation.json` and its siblings, as committed at `head`.
fn committed_bundles(repo: &Repo, head: &str) -> Result<Vec<Found>, String> {
    let files = repo.list_files(head, OUT_DIR)?;
    let mut dirs: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let prefix = format!("{OUT_DIR}/");
    for (blob, path) in files {
        let Some(rest) = path.strip_prefix(&prefix) else {
            continue;
        };
        let Some((dir, name)) = rest.split_once('/') else {
            continue;
        };
        dirs.entry(dir.to_string())
            .or_default()
            .insert(name.to_string(), blob);
    }
    let mut history: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, blob) in repo.file_history(head, OUT_DIR)? {
        let dir = path
            .strip_prefix(&prefix)
            .and_then(|rest| rest.strip_suffix(&format!("/{RECEIPT_FILE}")));
        if let Some(dir) = dir.filter(|d| !d.contains('/')) {
            let blobs = history.entry(dir.to_string()).or_default();
            if !blobs.contains(&blob) {
                blobs.push(blob);
            }
        }
    }
    let mut found = Vec::new();
    for (dir, blobs) in dirs {
        let source = format!("{head}:{OUT_DIR}/{dir}");
        let current = blobs.get(RECEIPT_FILE).cloned();
        let Some(mut f) = read_found(repo, source, &blobs)? else {
            continue;
        };
        let earlier: Vec<&String> = history
            .get(&dir)
            .map(|h| h.iter().filter(|b| Some(*b) != current.as_ref()).collect())
            .unwrap_or_default();
        if earlier.len() > MAX_RECEIPT_VERSIONS {
            return Err(format!(
                "{OUT_DIR}/{dir}/{RECEIPT_FILE} has more than {MAX_RECEIPT_VERSIONS} earlier versions"
            ));
        }
        for blob in earlier {
            let bytes = repo.blob(blob)?;
            if bytes.len() as u64 > MAX_RECEIPT_BYTES {
                return Err(format!(
                    "an earlier {OUT_DIR}/{dir}/{RECEIPT_FILE} is larger than {MAX_RECEIPT_BYTES} bytes"
                ));
            }
            f.earlier_receipts.push(bytes);
        }
        found.push(f);
    }
    Ok(found)
}

/// Each run's whole results, pushed to `refs/vibecheck/results/<head>/<run>`.
/// A clone has them only after fetching `refs/vibecheck/*`.
fn results_refs(repo: &Repo) -> Result<Vec<Found>, String> {
    let mut found = Vec::new();
    for r in repo.refs(&format!("{RESULTS_REF_PREFIX}/"))? {
        let blobs: BTreeMap<String, String> = repo
            .list_files(&r, ".")?
            .into_iter()
            .map(|(blob, path)| (path, blob))
            .collect();
        if let Some(f) = read_found(repo, r, &blobs)? {
            found.push(f);
        }
    }
    Ok(found)
}

fn read_found(
    repo: &Repo,
    source: String,
    blobs: &BTreeMap<String, String>,
) -> Result<Option<Found>, String> {
    let Some(bundle_blob) = blobs.get(BUNDLE_FILE) else {
        return Ok(None);
    };
    let bundle_bytes = repo.blob(bundle_blob)?;
    let mut files = BTreeMap::new();
    let mut total = bundle_bytes.len() as u64;
    for (path, blob) in blobs {
        if path.starts_with("logs/") || path == RECEIPT_FILE {
            let bytes = repo.blob(blob)?;
            total += bytes.len() as u64;
            if total > MAX_PACK_BYTES {
                return Err(format!(
                    "evidence under {source} is larger than {MAX_PACK_BYTES} bytes"
                ));
            }
            files.insert(path.clone(), bytes);
        }
    }
    Ok(Some(Found {
        source,
        bundle_bytes,
        files,
        earlier_receipts: Vec::new(),
    }))
}

fn check_all(
    found: Vec<Found>,
    trust: &Trust,
    ledger_keys: &[TrustedKey],
) -> Result<Vec<Evidence>, String> {
    let mut by_hash: BTreeMap<String, Evidence> = BTreeMap::new();
    for f in found {
        let sha256 = sha256_hex(&f.bundle_bytes);
        let found_receipts: Vec<FoundReceipt> = f
            .files
            .get(RECEIPT_FILE)
            .into_iter()
            .chain(&f.earlier_receipts)
            .map(|bytes| checked_receipt(bytes, &f.bundle_bytes, ledger_keys))
            .collect();
        if let Some(e) = by_hash.get_mut(&sha256) {
            e.sources.push(f.source);
            for r in found_receipts {
                offer_receipt(e, Some(r));
            }
            continue;
        }
        if by_hash.len() == MAX_BUNDLES {
            return Err(format!("more than {MAX_BUNDLES} bundles"));
        }
        let (verdict, logs) = check_one(&f, trust);
        let mut e = Evidence {
            sha256: sha256.clone(),
            sources: vec![f.source],
            bytes: f.bundle_bytes,
            logs,
            verdict,
            receipt: None,
            attempts: Vec::new(),
        };
        for r in found_receipts {
            offer_receipt(&mut e, Some(r));
        }
        by_hash.insert(sha256, e);
    }
    Ok(by_hash.into_values().collect())
}

pub type FoundReceipt = (Vec<u8>, Result<Receipt, String>);

fn checked_receipt(bytes: &[u8], bundle: &[u8], ledger_keys: &[TrustedKey]) -> FoundReceipt {
    let unpinned = receipt::check_unpinned(bytes, bundle);
    let checked = if ledger_keys.is_empty() {
        unpinned
    } else {
        unpinned.and_then(|u| receipt::check(bytes, bundle, ledger_keys).or(Ok(u)))
    };
    (bytes.to_vec(), checked)
}

/// How much a receipt says, on the safe side: a pinned re-run that
/// disagreed outranks one that agreed, which outranks one that could not
/// run (the ledger retries only those, so an answer is always the later
/// one), which outranks a plain countersignature, which outranks an
/// unpinned or broken receipt.
fn receipt_rank(r: Option<&FoundReceipt>) -> u8 {
    match r {
        Some((_, Ok(r))) if r.pinned => match r.rerun.as_ref().map(|(o, _)| o.as_str()) {
            Some("disagrees") => 5,
            Some("agrees") => 4,
            Some(_) => 3,
            None => 2,
        },
        Some((_, Ok(_))) => 1,
        _ => 0,
    }
}

/// Keeps whichever receipt for this bundle says the most, by `receipt_rank`,
/// as the one that decides the run, and every other receipt that checks out
/// in `attempts`. A ledger re-runs a run again only after a re-run that
/// could not run, so a later answer outranks every earlier failed attempt,
/// and a disagreement outranks everything: nothing found reads cleaner.
fn offer_receipt(e: &mut Evidence, found: Option<FoundReceipt>) {
    let Some(found) = found else {
        return;
    };
    let same = |a: &FoundReceipt| a.0 == found.0;
    if e.receipt.as_ref().is_some_and(same) || e.attempts.iter().any(same) {
        return;
    }
    let keep = if receipt_rank(Some(&found)) > receipt_rank(e.receipt.as_ref()) {
        e.receipt.replace(found)
    } else {
        Some(found)
    };
    if let Some(r) = keep.filter(|r| r.1.is_ok()) {
        e.attempts.push(r);
    }
}

/// `vibecheck submit` saves each run's receipt as
/// `.vibecheck/out/<dir>/receipt.json` beside the bundle in the working copy
/// and does not commit it. A receipt proves itself (the ledger's signature
/// over this exact bundle's hash), so one found there is offered to the
/// bundle it names, but only to a bundle already found in the repository:
/// nothing in the working copy adds or changes a run.
fn attach_saved_receipts(
    repo: &Repo,
    evidence: &mut [Evidence],
    ledger_keys: &[TrustedKey],
) -> Result<(), String> {
    let out = repo.root.join(OUT_DIR);
    let Ok(dirs) = std::fs::read_dir(&out) else {
        return Ok(());
    };
    for (i, entry) in dirs.enumerate() {
        if i == MAX_BUNDLES {
            return Err(format!("more than {MAX_BUNDLES} directories in {OUT_DIR}"));
        }
        let dir = entry.map_err(|e| format!("{}: {e}", out.display()))?.path();
        let (Some(bundle), Some(bytes)) = (
            read_bounded(&dir.join(BUNDLE_FILE), MAX_BUNDLE_BYTES)?,
            read_bounded(&dir.join(RECEIPT_FILE), MAX_RECEIPT_BYTES)?,
        ) else {
            continue;
        };
        let sha256 = sha256_hex(&bundle);
        if let Some(e) = evidence.iter_mut().find(|e| e.sha256 == sha256) {
            offer_receipt(e, Some(checked_receipt(&bytes, &bundle, ledger_keys)));
        }
    }
    Ok(())
}

/// The file's bytes, or `None` when it is not a regular file.
fn read_bounded(path: &std::path::Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Ok(None);
    }
    if meta.len() > max {
        return Err(format!("{} is larger than {max} bytes", path.display()));
    }
    std::fs::read(path)
        .map(Some)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The same checks as `vibecheck validate`, except the tree: a bundle is
/// matched to commits by the tree it attests, never by its head commit.
fn check_one(f: &Found, trust: &Trust) -> (Checked, BTreeMap<String, Vec<u8>>) {
    let bundle = match check_bundle(&f.bundle_bytes, trust) {
        Ok(b) => b,
        Err(reason) => {
            let tree = parse_strict(&f.bundle_bytes)
                .ok()
                .map(|(_, b)| b.subject.tree_hash);
            return (Checked::Rejected { reason, tree }, BTreeMap::new());
        }
    };
    let mut logs = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for step in bundle.all_steps() {
        let Some(bytes) = f.files.get(&step.log_path) else {
            let reason = format!(
                "log {} is missing, so what the step printed cannot be checked",
                step.log_path
            );
            return rejected(reason, &bundle);
        };
        if sha256_hex(bytes) != step.log_sha256 {
            let reason = format!(
                "log {} does not match its hash in the bundle",
                step.log_path
            );
            return rejected(reason, &bundle);
        }
        if seen.insert(step.log_path.clone()) {
            logs.insert(step.log_path.clone(), bytes.clone());
        }
    }
    if let Some(reason) = unmatched_failure_line(&bundle, &logs) {
        return rejected(reason, &bundle);
    }
    let signer = trust.signer(&bundle.signature.key_id);
    (
        Checked::Accepted {
            bundle: Box::new(bundle),
            signer,
        },
        logs,
    )
}

/// A new claim, or a kept claim's edited test, counts as failing on the old
/// code only through the line its record quotes from the old-code log; that
/// line must really be in the log.
fn unmatched_failure_line(b: &Attestation, logs: &BTreeMap<String, Vec<u8>>) -> Option<String> {
    let claims = b.claims.as_ref()?;
    let new = claims
        .new
        .iter()
        .map(|n| (&n.id, &n.before, &n.matched_line));
    let reruns = claims.kept.iter().filter_map(|k| {
        k.rerun
            .as_ref()
            .map(|r| (&k.id, &r.before, &r.matched_line))
    });
    for (id, before, line) in new.chain(reruns) {
        let Some(line) = line else {
            continue;
        };
        let found = logs.get(&before.log_path).is_some_and(|log| {
            let text = String::from_utf8_lossy(log);
            !line.contains('\n') && text.split('\n').any(|l| l.contains(line.as_str()))
        });
        if !found {
            return Some(format!(
                "claim {id}: the failure line it quotes is not in {}",
                before.log_path
            ));
        }
    }
    None
}

fn rejected(reason: String, bundle: &Attestation) -> (Checked, BTreeMap<String, Vec<u8>>) {
    (
        Checked::Rejected {
            reason,
            tree: Some(bundle.subject.tree_hash.clone()),
        },
        BTreeMap::new(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use vibecheck_core::receipt::Receipt;

    const FORGED: &[u8] =
        include_bytes!("../../crates/vibecheck-core/testdata/receipt/rerun-forged.json");

    fn evidence(rerun: Option<&str>) -> Evidence {
        let (_, bundle) = parse_strict(FORGED).unwrap();
        let receipt = Receipt {
            ledger_key_id: "k".into(),
            pinned: true,
            leaf_index: 0,
            tree_size: 1,
            received_at: "t".into(),
            submitter: "s".into(),
            ledger_checked: vec![],
            not_checked: vec![],
            rerun: rerun.map(|o| (o.to_string(), "why".to_string())),
        };
        Evidence {
            sha256: sha256_hex(FORGED),
            sources: vec![],
            bytes: FORGED.to_vec(),
            logs: BTreeMap::new(),
            verdict: Checked::Accepted {
                bundle: Box::new(bundle),
                signer: Signer::Unvouched,
            },
            receipt: Some((vec![], Ok(receipt))),
            attempts: vec![],
        }
    }

    fn status(e: Evidence) -> Status {
        let tree = match &e.verdict {
            Checked::Accepted { bundle, .. } => bundle.subject.tree_hash.clone(),
            Checked::Rejected { .. } => unreachable!(),
        };
        let info = CommitInfo {
            id: "c".into(),
            parents: vec![],
            author: String::new(),
            author_date: String::new(),
            committer: String::new(),
            subject: String::new(),
            trailers: vec![],
        };
        judge(info, tree, false, &[e]).status
    }

    #[test]
    fn a_disagreeing_rerun_is_never_verified() {
        // The forged bundle says pass on its own; only the ledger's re-run says otherwise.
        assert_eq!(status(evidence(None)), Status::Verified);
        assert_eq!(status(evidence(Some("agrees"))), Status::Verified);
        assert_eq!(status(evidence(Some("could_not_run"))), Status::Verified);
        assert_eq!(status(evidence(Some("disagrees"))), Status::Failed);
    }
}
