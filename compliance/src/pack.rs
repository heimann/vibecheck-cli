//! Writes an audit pack: the evidence itself, standard attestations over it,
//! the control map, a report, and a signed manifest of every file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, BUNDLE_FILE};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::{encode_public_key, key_id, Signer, Trust, TrustedKey};
use vibecheck_core::receipt::RECEIPT_FILE;

use crate::collect::{Checked, Collected, Status};
use crate::controls::{self, Fact, Facts, Judged};
use crate::limits::MAX_PACK_FILES;
use crate::report;
use crate::statements::{self, envelope};

pub const MANIFEST: &str = "manifest.json";
pub const MANIFEST_DSSE: &str = "manifest.dsse.json";
pub const EXPORTER_KEY: &str = "exporter.pub";
pub const VERIFY_PY: &str = include_str!("../verify/verify.py");

pub struct PackInput<'a> {
    pub repo_url: Option<String>,
    pub base: String,
    pub head: String,
    pub generated_at: String,
    pub collected: &'a Collected,
    pub trust: &'a Trust,
    pub ledger_keys: &'a [TrustedKey],
}

/// Files of the pack, by relative path, before they are written.
pub struct Pack {
    pub files: BTreeMap<String, Vec<u8>>,
}

impl Pack {
    fn add(&mut self, path: String, bytes: Vec<u8>) -> Result<(), String> {
        if self.files.len() == MAX_PACK_FILES {
            return Err(format!(
                "the pack would hold more than {MAX_PACK_FILES} files"
            ));
        }
        assert!(!path.starts_with('/') && !path.split('/').any(|p| p == ".." || p.is_empty()));
        if self.files.insert(path.clone(), bytes).is_some() {
            return Err(format!("{path} would be written twice"));
        }
        Ok(())
    }

    fn add_json(&mut self, path: &str, value: &Value) -> Result<(), String> {
        let mut bytes = canonical_bytes(value)?;
        bytes.push(b'\n');
        self.add(path.to_string(), bytes)
    }
}

/// Facts recomputed from the pack's own contents; see controls.toml.
pub fn facts(c: &Collected, trust: &Trust) -> Facts {
    let counted = counted(c);
    Facts {
        every_change_verified: !c.commits.is_empty()
            && c.commits.iter().all(|x| x.status == Status::Verified),
        no_config_change: counted.iter().all(|(_, b, _)| !b.change.config_changed),
        producer_key_pinned: trust.strict()
            && !counted.is_empty()
            && counted.iter().all(|(_, _, s)| *s != Signer::Unvouched),
        behavior_claims: every_change_shown(c, &counted),
        countersigned: !counted.is_empty()
            && c.evidence
                .iter()
                .filter(|e| counted.iter().any(|(s, _, _)| *s == e.sha256))
                .all(|e| e.countersigned().is_some()),
        independently_re_run: !counted.is_empty()
            && c.evidence
                .iter()
                .filter(|e| counted.iter().any(|(s, _, _)| *s == e.sha256))
                .all(|e| e.countersigned().is_some_and(|r| r.re_ran())),
    }
}

/// Every change is verified, and every passing run on it says the change
/// was shown (contract 1): never true for runs without claims. By the gate's
/// claim graph at each run's code, no claim may be broken, and a kept claim
/// that holds only for its old cases (the change touched code it depends on)
/// must be cleared by other evidence there, such as a review (contract 7).
/// Any live evidence record that cannot be checked might be one that says
/// broken, so it leaves this unmet too, unless it says (unchecked) it is
/// about another wording or other dependencies of a claim at that run's code.
fn every_change_shown(c: &Collected, counted: &[Counted<'_>]) -> bool {
    !c.commits.is_empty()
        && c.commits.iter().all(|x| x.status == Status::Verified)
        && counted
            .iter()
            .filter(|(_, b, _)| b.result == vibecheck_core::bundle::Verdict::Pass)
            .all(|(sha, b, _)| {
                let shown = b.claims.as_ref().is_some_and(|p| {
                    p.evidence == Some(vibecheck_core::bundle::EvidenceKind::Shown)
                });
                shown
                    && c.runs.get(*sha).is_some_and(|r| {
                        r.still_old_cases_only().is_empty()
                            && r.broken().is_empty()
                            && r.blocking.is_empty()
                    })
            })
}

type Counted<'a> = (&'a str, &'a vibecheck_core::bundle::Attestation, Signer);

/// Accepted bundles that cover a commit in the range.
pub fn counted(c: &Collected) -> Vec<Counted<'_>> {
    c.evidence
        .iter()
        .filter_map(|e| match &e.verdict {
            Checked::Accepted { bundle, signer }
                if c.commits.iter().any(|x| x.accepted.contains(&e.sha256)) =>
            {
                Some((e.sha256.as_str(), bundle.as_ref(), *signer))
            }
            _ => None,
        })
        .collect()
}

pub fn build(input: &PackInput<'_>, key: &SigningKey) -> Result<Pack, String> {
    let c = input.collected;
    let mut pack = Pack {
        files: BTreeMap::new(),
    };
    let mut lines: Vec<u8> = Vec::new();
    for e in &c.evidence {
        let dir = format!("evidence/{}", e.sha256);
        pack.add(format!("{dir}/{BUNDLE_FILE}"), e.bytes.clone())?;
        for (path, bytes) in &e.logs {
            pack.add(format!("{dir}/{path}"), bytes.clone())?;
        }
        if let Some((bytes, Ok(_))) = &e.receipt {
            pack.add(format!("{dir}/{RECEIPT_FILE}"), bytes.clone())?;
        }
        // Every other receipt for this run, such as re-runs that could not
        // run before a retry answered, so the reader sees them too.
        for (bytes, _) in &e.attempts {
            pack.add(
                format!("{dir}/attempts/{}.json", sha256_hex(bytes)),
                bytes.clone(),
            )?;
        }
        let Checked::Accepted { bundle, .. } = &e.verdict else {
            continue;
        };
        let value: Value = serde_json::from_slice(&e.bytes)
            .map_err(|err| format!("bundle {}: {err}", e.sha256))?;
        let made = [
            (
                "run",
                statements::run_statement(&value, bundle, &e.logs, &e.sources),
            ),
            ("test-result", statements::test_result_statement(bundle)),
            (
                "provenance",
                statements::provenance_statement(&e.sha256, bundle, &e.logs),
            ),
        ];
        for (name, statement) in made {
            let env = envelope(&statement, key)?;
            lines.extend(canonical_bytes(&env)?);
            lines.push(b'\n');
            pack.add_json(&format!("attestations/{}.{name}.dsse.json", e.sha256), &env)?;
        }
    }
    pack.add("attestations.intoto.jsonl".into(), lines)?;
    add_records(&mut pack, c)?;

    let catalog = controls::catalog()?;
    let facts = facts(c, input.trust);
    let judged = controls::judge(&catalog, &facts);
    let summary = summary_json(input, &facts);
    pack.add_json("summary.json", &summary)?;
    pack.add_json("commits.json", &commits_json(c))?;
    pack.add_json("claims.json", &claims_json(c))?;
    pack.add_json("controls.json", &controls_json(&catalog, &judged, &facts))?;
    pack.add(
        "report.md".into(),
        report::render(input, &facts, &catalog, &judged).into_bytes(),
    )?;
    pack.add("verify.py".into(), VERIFY_PY.as_bytes().to_vec())?;
    pack.add("README.md".into(), report::readme().into_bytes())?;
    pack.add(
        EXPORTER_KEY.into(),
        encode_public_key(&key.verifying_key()).into_bytes(),
    )?;
    sign_manifest(&mut pack, input, key)?;
    Ok(pack)
}

/// Each per-claim evidence record that checks out (live or retired), with
/// its logs and receipt; and the record file of each live one that does
/// not, so a reader can see for itself what it says it is about.
fn add_records(pack: &mut Pack, c: &Collected) -> Result<(), String> {
    for r in c
        .records
        .iter()
        .filter(|r| r.unchecked() && !r.bytes.is_empty())
    {
        pack.add(
            format!(
                "unchecked/{}/{}",
                r.sha256,
                vibecheck_core::evidence::RECORD_FILE
            ),
            r.bytes.clone(),
        )?;
    }
    for r in c.records.iter().filter(|r| r.valid().is_some()) {
        let dir = format!("records/{}", r.sha256);
        pack.add(
            format!("{dir}/{}", vibecheck_core::evidence::RECORD_FILE),
            r.bytes.clone(),
        )?;
        for (path, bytes) in &r.logs {
            pack.add(format!("{dir}/{path}"), bytes.clone())?;
        }
        if let Some(bytes) = &r.receipt {
            pack.add(format!("{dir}/{RECEIPT_FILE}"), bytes.clone())?;
        }
    }
    Ok(())
}

fn summary_json(input: &PackInput<'_>, facts: &Facts) -> Value {
    let c = input.collected;
    let count = |s: Status| c.commits.iter().filter(|x| x.status == s).count();
    let fact_list: Vec<Value> = Fact::ALL
        .iter()
        .map(|f| json!({"fact": f.as_str(), "holds": facts.holds(*f), "means": f.plain()}))
        .collect();
    json!({
        "schema": "vibecheck/audit-pack/v0",
        "repo": input.repo_url,
        "repo_self_reported": true,
        "base": input.base,
        "head": input.head,
        "generated_at": input.generated_at,
        "commits": c.commits.len(),
        "verified": count(Status::Verified),
        "inconsistent": count(Status::Inconsistent),
        "failed": count(Status::Failed),
        "no_evidence": count(Status::NoEvidence),
        "bundles_accepted": c.evidence.iter().filter(|e| matches!(e.verdict, Checked::Accepted { .. })).count(),
        "bundles_rejected": c.evidence.iter().filter(|e| matches!(e.verdict, Checked::Rejected { .. })).count(),
        "producer_keys_pinned": input.trust.strict(),
        "producer_key_ids": input.trust.listed.iter().flatten().map(|k| k.key_id.clone()).collect::<Vec<_>>(),
        "ledger_key_ids": input.ledger_keys.iter().map(|k| k.key_id.clone()).collect::<Vec<_>>(),
        "facts": fact_list,
    })
}

pub fn commits_json(c: &Collected) -> Value {
    let commits: Vec<Value> = c
        .commits
        .iter()
        .map(|x| {
            json!({
                "commit": x.info.id,
                "parents": x.info.parents,
                "tree": x.tree,
                "records_only": x.records_only,
                "author": x.info.author,
                "author_date": x.info.author_date,
                "committer": x.info.committer,
                "subject": x.info.subject,
                "trailers": x.info.trailers,
                "self_reported": ["author", "author_date", "committer", "subject", "trailers"],
                "status": x.status.as_str(),
                "accepted": x.accepted,
                "rejected": x.rejected,
            })
        })
        .collect();
    let rejected: Vec<Value> = c
        .evidence
        .iter()
        .filter_map(|e| match &e.verdict {
            Checked::Rejected { reason, tree } => {
                Some(json!({"bundle": e.sha256, "reason": reason, "claimed_tree": tree, "found_at": e.sources}))
            }
            Checked::Accepted { .. } => None,
        })
        .collect();
    let accepted: Vec<Value> = c
        .evidence
        .iter()
        .filter_map(|e| match &e.verdict {
            Checked::Accepted { bundle, signer } => Some(json!({
                "bundle": e.sha256,
                "tree": bundle.subject.tree_hash,
                "head_commit": bundle.subject.head_commit,
                "result": bundle.result.as_str(),
                "finished_at": bundle.finished_at,
                "signer_key_id": bundle.signature.key_id,
                "signer_pinned": *signer != Signer::Unvouched,
                "old_cases_only": bundle.claims.as_ref().map(|p| p.old_cases_only()).unwrap_or_default(),
                "countersigned_by": e.countersigned().map(|r| r.ledger_key_id.clone()),
                "ledger_checked": e.countersigned().map(|r| r.ledger_checked.clone()),
                "rerun": e.countersigned().and_then(|r| r.rerun.as_ref()).map(|(outcome, why)| json!({"outcome": outcome, "reason": why})),
                "failed_rerun_attempts": e.failed_attempts(),
                "found_at": e.sources,
            })),
            Checked::Rejected { .. } => None,
        })
        .collect();
    json!({
        "commits": commits,
        "accepted": accepted,
        "rejected": rejected,
    })
}

/// Every per-claim evidence record found, and every counted run's claim
/// states by the gate's claim graph, with the claim definitions they were
/// judged by (each hashes to its claim_sha256, so a reader can check it).
pub fn claims_json(c: &Collected) -> Value {
    let records: Vec<Value> = c
        .records
        .iter()
        .map(|r| match &r.verdict {
            Ok(v) => json!({
                "record": r.sha256,
                "found_at": r.found_at,
                "counted": true,
                "counts_for_claim": r.counts().is_some(),
                "retired": r.retired.as_ref().map(|reason| json!({"reason": reason})),
                "kind": v.kind,
                "claim": v.claim_id,
                "claim_sha256": v.claim_sha256,
                "deps_sha256": v.deps_sha256,
                "tree": v.tree_hash,
                "outcome": v.outcome.as_str(),
                "strength": v.strength.map(|s| s.as_str()),
                "trust": v.trust.as_str(),
                "environment": v.environment,
                "producer_key_id": r.key_id,
                "not_proven": v.not_proven,
            }),
            Err(why) => json!({
                "found_at": r.found_at,
                "counted": false,
                "why_not": why,
                "retired": r.retired.as_ref().map(|reason| json!({"reason": reason})),
                "unchecked_record": (r.unchecked() && !r.bytes.is_empty()).then_some(&r.sha256),
            }),
        })
        .collect();
    let mut definitions = BTreeMap::new();
    let runs: Vec<Value> = c
        .runs
        .iter()
        .map(|(sha, r)| {
            definitions.extend(r.definitions.iter().map(|(k, v)| (k.clone(), v.clone())));
            json!({
                "bundle": sha,
                "old_cases_only": r.old_cases_only,
                "cleared_by_other_evidence": r.cleared(),
                "still_old_cases_only": r.still_old_cases_only(),
                "broken": r.broken(),
                "blocking_unchecked_records": r.blocking,
                "claims": r.views,
            })
        })
        .collect();
    json!({
        "rule": "the gate's claim graph (vibecheck-gate-core), with self-signed trust and evidence counted only on the run's exact code",
        "records": records,
        "runs": runs,
        "definitions": definitions,
    })
}

fn controls_json(catalog: &controls::Catalog, judged: &[Judged], facts: &Facts) -> Value {
    let facts: BTreeMap<&str, bool> = Fact::ALL
        .iter()
        .map(|f| (f.as_str(), facts.holds(*f)))
        .collect();
    json!({
        "frameworks": catalog.framework,
        "facts": facts,
        "controls": judged,
        "catalog_sha256": sha256_hex(controls::CATALOG.as_bytes()),
    })
}

/// An in-toto statement whose subjects are every other file in the pack, in a
/// DSSE envelope signed by the exporter key.
fn sign_manifest(pack: &mut Pack, input: &PackInput<'_>, key: &SigningKey) -> Result<(), String> {
    let subjects: Vec<Value> = pack
        .files
        .iter()
        .map(|(path, bytes)| json!({"name": path, "digest": {"sha256": sha256_hex(bytes)}}))
        .collect();
    let statement = json!({
        "_type": statements::STATEMENT_TYPE,
        "subject": subjects,
        "predicateType": statements::pack_predicate(),
        "predicate": {
            "base": input.base,
            "head": input.head,
            "generated_at": input.generated_at,
            "exporter_key_id": key_id(&key.verifying_key()),
            "files": pack.files.len(),
        },
    });
    pack.add_json(MANIFEST, &statement)?;
    let env = envelope(&statement, key)?;
    pack.add_json(MANIFEST_DSSE, &env)
}

/// Writes the pack into `out`, which must not exist yet.
pub fn write(pack: &Pack, out: &Path) -> Result<(), String> {
    if out.exists() {
        return Err(format!(
            "{} already exists; choose a new directory",
            out.display()
        ));
    }
    let tmp = PathBuf::from(format!("{}.partial", out.display()));
    if tmp.exists() {
        std::fs::remove_dir_all(&tmp)
            .map_err(|e| format!("cannot clear {}: {e}", tmp.display()))?;
    }
    for (path, bytes) in &pack.files {
        let file = tmp.join(path);
        if let Some(parent) = file.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::write(&file, bytes).map_err(|e| format!("{}: {e}", file.display()))?;
    }
    std::fs::rename(&tmp, out).map_err(|e| format!("cannot move the pack into place: {e}"))
}
