//! `vibecheck evidence add <record>`: keep a record another tool produced
//! (a reviewer, a simulation run, a runtime probe) beside the code, under
//! `.vibecheck/evidence/<id>/<record sha256>/`, and commit it. Nothing is
//! stored unless the shared checker accepts it and it is about a claim, as
//! worded now, and code this repo has. Storing it decides nothing: readers
//! check it again, against their own pinned keys, before it counts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::claims;
use crate::evidence::{check, safe_relative, RawRecord, Valid, RECORD_FILE};
use crate::flow::records::{store, EVIDENCE_DIR};
use crate::flow::submit::load_ledger_keys;
use crate::flow::{absolute, internal, random_suffix, stopped, Exit, Stop, EXIT_FAIL, EXIT_PASS};
use crate::limits::MAX_RECEIPT_BYTES;
use crate::limits::{MAX_CLAIMS_BYTES, MAX_LOGS_PER_RECORD, MAX_LOG_READ_BYTES, MAX_RECORD_BYTES};
use crate::receipt::RECEIPT_FILE;
use crate::traits::World;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddArgs {
    /// `record.json`, or the directory holding it and its logs.
    pub record: PathBuf,
    /// The claims file that defines the record's claim, as a path from the
    /// repo root: `claims.toml` unless `--claims` names another.
    pub claims_file: String,
}

pub fn run(w: &World, args: &AddArgs) -> Exit {
    match add(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

fn add(w: &World, args: &AddArgs) -> Result<Exit, Stop> {
    let cwd = w.fs.current_dir().map_err(internal)?;
    let repo = w.git.repo_root(&cwd).map_err(Stop::Usage)?;
    let path = absolute(&cwd, &args.record)?;
    let file = if path.ends_with(RECORD_FILE) {
        path
    } else {
        path.join(RECORD_FILE)
    };
    let dir = file
        .parent()
        .ok_or_else(|| Stop::Usage("bad record path".into()))?
        .to_path_buf();
    let raw = match read_raw(w, &file, &dir) {
        Ok(raw) => raw,
        Err(e) => return Ok(refuse(&e)),
    };
    // Pinned ledger keys, so a probe record the ledger signed can be
    // stored; a probe signed by any other key is refused.
    let ledger = load_ledger_keys(w, &[])?;
    let valid = match check(&raw, &ledger) {
        Ok(v) => v,
        Err(e) => return Ok(refuse(&format!("{}: {e}", file.display()))),
    };
    let current = match fits_repo(w, &repo, &args.claims_file, &valid) {
        Ok(current) => current,
        Err(e) => return Ok(refuse(&e)),
    };
    let mut files = raw.logs.clone();
    if let Some(receipt) = &raw.receipt {
        files.insert(RECEIPT_FILE.to_string(), receipt.clone());
    }
    let rel = format!(
        "{EVIDENCE_DIR}/{}/{}/{RECORD_FILE}",
        valid.claim_id, valid.record_sha256
    );
    let at_head = w
        .git
        .read_file_at(&repo, "HEAD", &rel, MAX_RECORD_BYTES)
        .map_err(internal)?;
    if at_head.as_deref() == Some(raw.bytes.as_slice()) {
        return Ok(Exit {
            code: EXIT_PASS,
            stdout: format!("already stored in {rel}; nothing to commit\n"),
        });
    }
    let suffix = random_suffix(w)?;
    let stored = store(w, &repo, &valid.claim_id, &raw.bytes, &files, &suffix).map_err(internal)?;
    let message = format!("vibecheck: {} evidence for {}", valid.kind, valid.claim_id);
    w.git
        .commit_proof(&repo, std::slice::from_ref(&stored), &message)
        .map_err(internal)?;
    Ok(Exit {
        code: EXIT_PASS,
        stdout: added(&valid, &repo, &stored, current),
    })
}

/// The record and every file it lists, read from beside it, bounded.
pub(crate) fn read_raw(w: &World, file: &Path, dir: &Path) -> Result<RawRecord, String> {
    let bytes =
        w.fs.read(file, MAX_RECORD_BYTES)
            .map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let value: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("{}: not JSON: {e}", file.display()))?;
    let listed = value["logs"].as_array().cloned().unwrap_or_default();
    if listed.len() > MAX_LOGS_PER_RECORD {
        return Err(format!("lists more than {MAX_LOGS_PER_RECORD} logs"));
    }
    let mut logs = BTreeMap::new();
    for log in &listed {
        let rel = log["path"].as_str().unwrap_or_default();
        if !safe_relative(rel) {
            return Err(format!(
                "log path {rel:?} is not a plain path beside the record"
            ));
        }
        let bytes =
            w.fs.read(&dir.join(rel), MAX_LOG_READ_BYTES)
                .map_err(|e| format!("cannot read log {rel}: {e}"))?;
        logs.insert(rel.to_string(), bytes);
    }
    let receipt_file = dir.join(RECEIPT_FILE);
    let receipt = if w.fs.exists(&receipt_file)? {
        Some(w.fs.read(&receipt_file, MAX_RECEIPT_BYTES)?)
    } else {
        None
    };
    Ok(RawRecord {
        origin: file.display().to_string(),
        bytes,
        logs,
        receipt,
    })
}

/// Refuses a record about a claim this repo does not define as worded at
/// HEAD, or about a commit this repo does not have with that tree. Returns
/// whether its dependencies match HEAD's, so it can count for HEAD.
fn fits_repo(w: &World, repo: &Path, file: &str, v: &Valid) -> Result<bool, String> {
    let head = w
        .git
        .resolve_commit(repo, "HEAD")?
        .ok_or("the repo has no commits")?;
    let defined = match w.git.read_file_at(repo, &head, file, MAX_CLAIMS_BYTES)? {
        Some(bytes) => claims::parse(&bytes).map_err(|e| format!("{file}: {e}"))?,
        None => return Err(format!("there is no {file} at HEAD")),
    };
    let claim = defined
        .iter()
        .find(|c| c.id == v.claim_id)
        .ok_or_else(|| format!("{file} at HEAD has no claim {:?}", v.claim_id))?;
    if claim.sha256()? != v.claim_sha256 {
        return Err(format!(
            "the record is about a different wording of claim {:?} than {file} at HEAD",
            v.claim_id
        ));
    }
    let known = w.git.resolve_commit(repo, &v.commit)?;
    if known.as_deref() != Some(v.commit.as_str()) || w.git.tree_of(repo, &v.commit)? != v.tree_hash
    {
        return Err(format!(
            "the record is about commit {} with tree {}, which this repo does not have",
            v.commit, v.tree_hash
        ));
    }
    let tree = claims::parse_ls_tree(&w.git.ls_tree(repo, &head)?)?;
    Ok(claims::deps_sha256(claim, &tree) == v.deps_sha256)
}

fn added(v: &Valid, repo: &Path, stored: &Path, current: bool) -> String {
    let shown = stored.strip_prefix(repo).unwrap_or(stored).display();
    let strength = v.strength.map_or("no strength", |s| s.as_str());
    let mut out = format!(
        "added {} evidence for claim {}: {}, {}, {}\nstored in {shown}\n",
        v.kind,
        v.claim_id,
        v.outcome.as_str(),
        strength,
        v.trust.as_str()
    );
    if !current {
        out.push_str(
            "does not count for HEAD: the files the claim depends on changed since this record\n",
        );
    }
    out.push_str("not proven:\n");
    for line in &v.not_proven {
        out.push_str(&format!("  - {line}\n"));
    }
    out
}

fn refuse(why: &str) -> Exit {
    Exit {
        code: EXIT_FAIL,
        stdout: format!("refused, nothing stored: {why}\n"),
    }
}
