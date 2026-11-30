//! After a run, one signed `vibecheck/evidence/v1` record for each claim
//! whose test it ran, under `.vibecheck/evidence/<id>/<record sha256>/`,
//! with its logs beside it. The bundle stays the source of truth: records
//! are derived from it, a failure to write them never changes the result,
//! and each one says only what `evidence::check` recomputes from its body.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use serde_json::Value;

use crate::bundle::{
    canonical_bytes, failed_before, signing_bytes, Attestation, Signature, StepRecord,
    SIGNATURE_ALG,
};
use crate::claims::{self, Claim, TestKind, CLAIMS_FILE};
use crate::digest::sha256_hex;
use crate::evidence::{
    self, ClaimRef, LogRef, ProducedBy, Record, SimulationBody, Subject, TestBody, NP_FORGED,
    NP_HERMETIC, NP_MEANING, RECORD_FILE, SCHEMA,
};
use crate::keys::{encode_public_key, key_id, sign};
use crate::limits::{MAX_CLAIMS_BYTES, MAX_LOG_READ_BYTES};
use crate::traits::World;

pub const EVIDENCE_DIR: &str = ".vibecheck/evidence";
pub const NP_DEPENDS_ON: &str = "that depends_on lists everything the claim depends on";

type Logs = BTreeMap<String, Vec<u8>>;

const AFTER_LOG: &str = "logs/after.log";
const BEFORE_LOG: &str = "logs/before.log";

/// What the run did for one claim, as a record body will hold it.
struct Ran<'a> {
    id: &'a str,
    says: &'a str,
    claim_sha256: &'a str,
    deps_sha256: &'a str,
    after: &'a StepRecord,
    /// Only when the old-code run counts as failing the way an assertion does.
    before: Option<(&'a StepRecord, &'a str, &'a str)>,
    /// The old code it ran on: the run's base, or a kept claim's origin.
    base: &'a str,
}

/// Writes the records and returns their directories, for the proof commit.
/// The keys a record is signed with: the producer's, and the agent's
/// session when it is signed in.
pub struct Signer<'a> {
    pub key: &'a SigningKey,
    pub session: Option<&'a crate::session::SignedIn>,
}

pub fn write(
    w: &World,
    repo: &Path,
    out_dir: &Path,
    bundle: &Attestation,
    key: &Signer,
    suffix: &str,
) -> Result<Vec<PathBuf>, String> {
    let Some(c) = &bundle.claims else {
        return Ok(Vec::new());
    };
    let defined = defined_claims(w, repo, &bundle.subject.head_commit)?;
    let mut ran = Vec::new();
    for n in &c.new {
        let before = failed_before(c, n)
            .then(|| {
                n.matched_line
                    .as_deref()
                    .map(|m| (&n.before, n.fails_with.as_str(), m))
            })
            .flatten();
        ran.push(Ran {
            id: &n.id,
            says: &n.says,
            claim_sha256: &n.claim_sha256,
            deps_sha256: &n.deps_sha256,
            after: &n.after,
            before,
            base: &bundle.subject.base_commit,
        });
    }
    for k in &c.kept {
        // A failing old test is the run that breaks the claim, so it is the
        // one recorded; a holding record from the edited test would hide it.
        let after = match &k.old_test {
            Some(o) if !crate::bundle::succeeded(o) => o,
            _ => &k.after,
        };
        // An edited test that failed on the old code shows the change for
        // this claim too; the record says so, against the same base.
        let before = k
            .shown_again(c)
            .then(|| {
                k.rerun.as_ref().and_then(|r| {
                    r.matched_line
                        .as_deref()
                        .map(|m| (&r.before, r.fails_with.as_str(), m))
                })
            })
            .flatten();
        ran.push(Ran {
            id: &k.id,
            says: &k.says,
            claim_sha256: &k.claim_sha256,
            deps_sha256: &k.deps_sha256,
            after,
            before,
            base: k
                .rerun
                .as_ref()
                .and_then(|r| r.origin.as_ref())
                .map_or(&bundle.subject.base_commit, |o| &o.commit),
        });
    }
    let mut dirs = Vec::with_capacity(ran.len());
    for r in &ran {
        let claim = defined.iter().find(|d| d.id == r.id);
        let (bytes, logs) = record_bytes(out_dir, bundle, r, claim, key, w)?;
        dirs.push(store(w, repo, r.id, &bytes, &logs, suffix)?);
    }
    Ok(dirs)
}

fn defined_claims(w: &World, repo: &Path, head: &str) -> Result<Vec<Claim>, String> {
    match w
        .git
        .read_file_at(repo, head, CLAIMS_FILE, MAX_CLAIMS_BYTES)?
    {
        Some(bytes) => claims::parse(&bytes),
        None => Ok(Vec::new()),
    }
}

/// The step as the record holds it: its log beside the record.
fn moved(s: &StepRecord, log_path: &str) -> StepRecord {
    StepRecord {
        log_path: log_path.to_string(),
        ..s.clone()
    }
}

/// The record's kind and body, and the logs they point at.
fn body(
    w: &World,
    out_dir: &Path,
    r: &Ran,
    claim: Option<&Claim>,
) -> Result<(&'static str, Value, Logs), String> {
    let mut logs = BTreeMap::new();
    let after_bytes =
        w.fs.read(&out_dir.join(&r.after.log_path), MAX_LOG_READ_BYTES)?;
    logs.insert(AFTER_LOG.to_string(), after_bytes);
    let after = moved(r.after, AFTER_LOG);
    let simulation = claim
        .and_then(|c| c.test.as_ref())
        .is_some_and(|t| t.kind == TestKind::Simulation);
    let sim_body = simulation
        .then(|| sim_body(&after, &logs[AFTER_LOG]))
        .flatten();
    let (kind, body) = match sim_body {
        Some(b) => (
            "simulation",
            serde_json::to_value(b).map_err(|e| e.to_string())?,
        ),
        None => {
            let mut body = TestBody {
                after,
                before: None,
                fails_with: None,
                matched_line: None,
            };
            if let Some((before, fails_with, matched)) = r.before {
                let bytes =
                    w.fs.read(&out_dir.join(&before.log_path), MAX_LOG_READ_BYTES)?;
                logs.insert(BEFORE_LOG.to_string(), bytes);
                body.before = Some(moved(before, BEFORE_LOG));
                body.fails_with = Some(fails_with.to_string());
                body.matched_line = Some(matched.to_string());
            }
            (
                "test",
                serde_json::to_value(body).map_err(|e| e.to_string())?,
            )
        }
    };
    Ok((kind, body, logs))
}

fn record_bytes(
    out_dir: &Path,
    bundle: &Attestation,
    r: &Ran,
    claim: Option<&Claim>,
    signer: &Signer,
    w: &World,
) -> Result<(Vec<u8>, Logs), String> {
    let key = signer.key;
    let (kind, body, logs) = body(w, out_dir, r, claim)?;
    let mut not_proven = vec![
        NP_MEANING.to_string(),
        NP_FORGED.to_string(),
        NP_HERMETIC.to_string(),
    ];
    if claim.is_none_or(Claim::narrowed) {
        not_proven.push(NP_DEPENDS_ON.to_string());
    }
    if signer.session.is_some() {
        not_proven.push(crate::session::NOT_PROVEN_PEOPLE.to_string());
        not_proven.push(crate::session::NOT_PROVEN_WINDOW.to_string());
    }
    let verifying = key.verifying_key();
    let mut record = Record {
        schema: SCHEMA.into(),
        kind: kind.into(),
        claim: ClaimRef {
            id: r.id.into(),
            claim_sha256: r.claim_sha256.into(),
            says: r.says.into(),
        },
        subject: Subject {
            repo: bundle.subject.repo.clone(),
            commit: bundle.subject.head_commit.clone(),
            tree_hash: bundle.subject.tree_hash.clone(),
            base_commit: Some(r.base.to_string()),
            deps_sha256: r.deps_sha256.into(),
        },
        outcome: String::new(),
        strength: None,
        produced_by: ProducedBy {
            role: "agent".into(),
            tool: format!("vibecheck {}", bundle.environment.vibecheck_version),
            session: bundle.agent.session.clone(),
        },
        produced_at: bundle.finished_at.clone(),
        body,
        logs: logs
            .iter()
            .map(|(path, bytes)| LogRef {
                path: path.clone(),
                sha256: sha256_hex(bytes),
            })
            .collect(),
        not_proven,
        session: None,
        signature: Signature {
            alg: SIGNATURE_ALG.into(),
            key_id: key_id(&verifying),
            public_key: encode_public_key(&verifying).trim_end().to_string(),
            sig: String::new(),
        },
    };
    let (outcome, strength) = evidence::derive(&record, &logs)?;
    record.outcome = outcome.as_str().into();
    record.strength = strength.map(|s| s.as_str().to_string());
    let mut value = serde_json::to_value(&record).map_err(|e| e.to_string())?;
    crate::session::attach(&mut value, signer.session)?;
    record.session = value
        .get("session")
        .map(|b| serde_json::from_value(b.clone()))
        .transpose()
        .map_err(|e| e.to_string())?;
    record.signature.sig = sign(key, &signing_bytes(&value)?);
    let value: Value = serde_json::to_value(&record).map_err(|e| e.to_string())?;
    let mut bytes = canonical_bytes(&value)?;
    bytes.push(b'\n');
    Ok((bytes, logs))
}

/// A simulation body when the log is a simulation driver's, else `None`
/// and the run is recorded as a plain test.
fn sim_body(after: &StepRecord, log: &[u8]) -> Option<SimulationBody> {
    let text = std::str::from_utf8(log).ok()?;
    let (inputs, summary) = vibecheck_sim::judge::summarize(text).ok()?;
    // A log with no property report is not a driver's, even when it names a
    // count of inputs: as a simulation body the checker would refuse it.
    if summary.properties.is_empty() {
        return None;
    }
    Some(SimulationBody {
        after: after.clone(),
        inputs,
        report: serde_json::to_value(summary).ok()?,
    })
}

/// Written beside its final place, then renamed in, so a crash never leaves
/// a half-written record where readers look.
pub(crate) fn store(
    w: &World,
    repo: &Path,
    id: &str,
    bytes: &[u8],
    logs: &Logs,
    suffix: &str,
) -> Result<PathBuf, String> {
    let parent = repo.join(EVIDENCE_DIR).join(id);
    let dir = parent.join(sha256_hex(bytes));
    if w.fs.exists(&dir.join(RECORD_FILE))? {
        return Ok(dir);
    }
    let tmp = parent.join(format!(".tmp-{suffix}"));
    if w.fs.exists(&tmp)? {
        w.fs.remove_dir_all(&tmp)?;
    }
    w.fs.create_dir_all(&tmp)?;
    for (path, log) in logs {
        let file = tmp.join(path);
        if let Some(parent) = file.parent() {
            w.fs.create_dir_all(parent)?;
        }
        w.fs.write_atomic(&file, log, false)?;
    }
    w.fs.write_atomic(&tmp.join(RECORD_FILE), bytes, false)?;
    if w.fs.exists(&dir)? {
        w.fs.remove_dir_all(&dir)?;
    }
    w.fs.rename(&tmp, &dir)?;
    Ok(dir)
}
