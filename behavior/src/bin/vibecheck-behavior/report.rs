//! What a comparison writes: every observation, the judged comparison, a
//! plain-words report, and one draft evidence record per claim that has a
//! `[claim.compare]` table that is new or reworded in this change.
//!
//! The counts never round up. An input that did not run on both versions is
//! "not compared", one with noise is "can't tell" for the noisy parts, and
//! only inputs compared with no noise at all count toward `shown_broadly`.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};
use vibecheck_core::bundle::canonical_bytes;
use vibecheck_core::flow::verify::strip_credentials;
use vibecheck_core::keys::{encode_public_key, key_id, sign};

use crate::claims::Declared;
use crate::engine::{short, InputResult, Judged, Plan, Runs, Verdict};
use crate::json;
use crate::limits;
use crate::run;

pub struct Summary {
    pub total: usize,
    pub fully: usize,
    pub same: usize,
    pub declared_only: usize,
    pub findings: usize,
    pub undeclared: usize,
    pub noisy: usize,
    pub not_compared: usize,
}

pub fn summarize(results: &[InputResult]) -> Summary {
    let mut s = Summary {
        total: results.len(),
        fully: 0,
        same: 0,
        declared_only: 0,
        findings: 0,
        undeclared: 0,
        noisy: 0,
        not_compared: 0,
    };
    for r in results {
        let undeclared = r.count(&Judged::Undeclared);
        let declared = r.count(&Judged::Declared(Vec::new()));
        s.undeclared += undeclared;
        match &r.verdict {
            Verdict::NotCompared(_) => s.not_compared += 1,
            Verdict::Compared { noisy_paths, .. } => {
                s.fully += usize::from(noisy_paths.is_empty());
                s.noisy += usize::from(!noisy_paths.is_empty());
                if undeclared > 0 {
                    s.findings += 1;
                } else if declared > 0 {
                    s.declared_only += 1;
                } else if noisy_paths.is_empty() {
                    s.same += 1;
                }
            }
        }
    }
    s
}

/// 0: every input compared fully and nothing undeclared differs.
/// 1: an undeclared difference. 5: no finding, but some of it can't tell.
pub fn exit_code(s: &Summary) -> i32 {
    if s.undeclared > 0 {
        1
    } else if s.not_compared > 0 || s.noisy > 0 {
        5
    } else {
        0
    }
}

pub fn write_observations(
    plan: &Plan,
    results: &[InputResult],
    old: &Runs,
    new: &Runs,
) -> Result<String, String> {
    let mut text = String::new();
    for (side, runs) in [("old", old), ("new", new)] {
        for (r, run_results) in runs.iter().enumerate() {
            for (i, obs) in run_results.iter().enumerate() {
                let sha = results
                    .get(i)
                    .map(|x| x.input.sha256.clone())
                    .unwrap_or_default();
                let src = results
                    .get(i)
                    .map(|x| x.input.source.clone())
                    .unwrap_or_default();
                let line = match obs {
                    Ok(v) => {
                        json!({"side": side, "run": r + 1, "input_sha256": sha, "source": src, "observation": v})
                    }
                    Err(why) => {
                        json!({"side": side, "run": r + 1, "input_sha256": sha, "source": src, "not_run": why})
                    }
                };
                text.push_str(&json::canonical(&line)?);
                text.push('\n');
            }
        }
    }
    run::write_atomic(&plan.out.join("observations.jsonl"), text.as_bytes())?;
    Ok(json::sha256_hex(text.as_bytes()))
}

fn judgment_value(j: &crate::engine::Judgment) -> Value {
    let side = |v: &Option<Value>| match v {
        Some(v) => json!(json::preview(&json::canonical(v).unwrap_or_default())),
        None => Value::Null,
    };
    let (judged, by) = match &j.judged {
        Judged::Declared(ids) => ("declared", json!(ids)),
        Judged::Undeclared => ("undeclared", json!([])),
        Judged::Noisy => ("noisy", json!([])),
    };
    json!({
        "path": json::path_text(&j.difference.path),
        "category": j.category,
        "old": side(&j.difference.old),
        "new": side(&j.difference.new),
        "judged": judged,
        "declared_by": by,
    })
}

fn result_value(r: &InputResult) -> Value {
    let mut v = json!({
        "input_sha256": r.input.sha256,
        "source": r.input.source,
        "input": json::preview(&r.input.canonical),
        "ignored": r.ignored.iter().collect::<Vec<_>>(),
    });
    match &r.verdict {
        Verdict::NotCompared(why) => v["not_compared"] = json!(why),
        Verdict::Compared {
            judgments,
            noisy_paths,
        } => {
            v["differences"] = Value::Array(judgments.iter().map(judgment_value).collect());
            v["noisy_paths"] = json!(noisy_paths
                .iter()
                .map(|p| json::path_text(p))
                .collect::<Vec<_>>());
        }
    }
    v
}

pub fn comparison_value(
    plan: &Plan,
    results: &[InputResult],
    s: &Summary,
    duplicates: usize,
    per_source: &[(String, usize)],
) -> Value {
    json!({
        "schema": vibecheck_behavior::judge::COMPARISON_SCHEMA,
        "base_commit": plan.base,
        "commit": plan.head,
        "tree_hash": plan.tree,
        "behavior_toml_changed": plan.config_changed,
        "config_outside_code": plan.outside_config.is_some(),
        "claims_outside_code": plan.outside_claims,
        "repeat": plan.config.repeat,
        "harness": plan.config.harness.run,
        // Exactly what judge::recompute reads back.
        "normalizers": plan.config.normalize,
        "categories": plan.config.category,
        "sources": per_source.iter().map(|(n, c)| json!({"name": n, "inputs": c})).collect::<Vec<_>>(),
        "duplicates_dropped": duplicates,
        "counts": {
            "inputs": s.total, "fully_compared": s.fully, "same": s.same,
            "only_declared_differences": s.declared_only, "with_findings": s.findings,
            "undeclared_differences": s.undeclared, "noisy": s.noisy, "not_compared": s.not_compared,
        },
        "retired_claims": plan.retired,
        "results": results.iter().map(result_value).collect::<Vec<_>>(),
    })
}

/// The minimum `not_proven` lines, plus what this comparison could not see.
fn not_proven(plan: &Plan, s: &Summary) -> Vec<String> {
    let mut lines = vec![
        "that the sentence and the evidence mean the same thing".to_string(),
        "that the record was not forged by something holding the producer's key".to_string(),
        "that the environment was hermetic".to_string(),
        "behavior of code the comparison did not call".to_string(),
        "behavior on inputs that were not run".to_string(),
        "that any input reached the changed code".to_string(),
        "that the harness observes every behavior the claim is about".to_string(),
        "that the harness, taken from the new code, drives the old code the way it was used before"
            .to_string(),
    ];
    for src in &plan.config.inputs {
        if let Some(template) = &src.template {
            let text = serde_json::to_string(template).unwrap_or_default();
            lines.push(format!(
                "behavior on inputs unlike what generator `{}` makes ({} inputs, seed {}, template {text})",
                src.name,
                src.count.unwrap_or(0),
                src.seed.unwrap_or(0)
            ));
        }
    }
    if !plan.rules.is_empty() {
        let paths: Vec<&str> = plan.rules.iter().map(|r| r.pattern.text()).collect();
        lines.push(format!(
            "differences hidden by the noise rules at: {}",
            paths.join(", ")
        ));
    }
    if s.not_compared > 0 || s.noisy > 0 {
        lines.push(format!(
            "{} of {} inputs run were not compared fully ({} could not run on both versions, {} had parts that changed between runs of the same code); only the other {} count as inputs",
            s.not_compared + s.noisy, s.total, s.not_compared, s.noisy, s.fully
        ));
    }
    if plan.config_changed {
        lines.push("that the change to behavior.toml did not weaken the comparison".to_string());
    }
    lines
}

/// One `comparison` record per claim with a behavior table, signed with
/// this machine's vibecheck key (`key`) so `vibecheck evidence add` can store
/// it. With no key it is left unsigned, and evidence add refuses it.
pub fn write_records(
    plan: &Plan,
    results: &[InputResult],
    s: &Summary,
    logs: &[(&str, String)],
    key: Option<&ed25519_dalek::SigningKey>,
) -> Result<Vec<(String, String)>, String> {
    // As verify writes it: no credentials, and "" with no origin remote.
    let repo_url = run::git(&plan.repo, &["remote", "get-url", "origin"])
        .map(|u| strip_credentials(u.trim()))
        .unwrap_or_default();
    let tracked = run::tracked(&plan.repo, &plan.head)?;
    let mut written = Vec::new();
    if plan.outside_claims {
        return Ok(written);
    }
    for d in &plan.declared {
        let Some(compare) = &d.claim.compare else {
            continue;
        };
        // Contract 6: only a new or changed claim declares; for a claim
        // unchanged since the base, every difference is undeclared.
        let none: Vec<String> = Vec::new();
        let declared = if d.changed { &compare.declared } else { &none };
        let differences = differences_for(results, declared);
        let undeclared = differences
            .iter()
            .filter(|v| v["declared"] == false)
            .count();
        let holds = s.fully >= limits::SHOWN_BROADLY_INPUTS && undeclared == 0;
        let outcome = if undeclared > 0 {
            "broken"
        } else if holds {
            "holds"
        } else {
            "inconclusive"
        };
        let mut record = json!({
            "schema": "vibecheck/evidence/v1",
            "kind": "comparison",
            "claim": crate::claims::says_value(d),
            "subject": {
                "repo": repo_url, "commit": plan.head, "tree_hash": plan.tree,
                "base_commit": plan.base, "deps_sha256": deps_sha256(d, &tracked),
            },
            "outcome": outcome,
            // The label the kind earns when it holds; readers check it only
            // on holding records (contract 6).
            "strength": "shown_broadly",
            "produced_by": {"role": "agent", "tool": concat!("vibecheck-behavior ", env!("CARGO_PKG_VERSION")), "session": plan.session},
            "produced_at": crate::time::now_rfc3339(),
            "body": {
                "inputs": s.fully,
                "called": plan.config.harness.called(),
                "differences": differences,
            },
            "logs": logs.iter().map(|(p, h)| json!({"path": p, "sha256": h})).collect::<Vec<_>>(),
            "not_proven": not_proven(plan, s),
        });
        let dir = plan.out.join("evidence").join(&d.claim.id);
        for (name, _) in logs {
            let bytes = run::read_bounded(&plan.out.join(name), limits::MAX_FILE_BYTES * 8)?;
            run::write_atomic(&dir.join(name), &bytes)?;
        }
        if let Some(key) = key {
            let unsigned = canonical_bytes(&record)?;
            let public = key.verifying_key();
            record["signature"] = json!({
                "alg": "ed25519",
                "key_id": key_id(&public),
                "public_key": encode_public_key(&public).trim_end(),
                "sig": sign(key, &unsigned),
            });
        }
        let mut bytes = canonical_bytes(&record)?;
        bytes.push(b'\n');
        run::write_atomic(&dir.join("record.json"), &bytes)?;
        written.push((d.claim.id.clone(), outcome.to_string()));
    }
    Ok(written)
}

/// Every non-noisy difference, one entry per input and category, with
/// `declared` true only when this claim lists the category.
fn differences_for(results: &[InputResult], declared: &[String]) -> Vec<Value> {
    let mut out = Vec::new();
    for r in results {
        if let Verdict::Compared { judgments, .. } = &r.verdict {
            let mut cats: Vec<&str> = judgments
                .iter()
                .filter(|j| j.judged != Judged::Noisy)
                .map(|j| j.category.as_str())
                .collect();
            cats.sort_unstable();
            cats.dedup();
            for c in cats {
                out.push(json!({
                    "input_sha256": r.input.sha256,
                    "category": c,
                    "declared": declared.iter().any(|d| d == c),
                }));
            }
        }
    }
    out
}

/// The contract's `deps_sha256`: `<mode> <blob> <path>\n` for each tracked
/// file matching `depends_on` or `test.files`, sorted by path.
pub fn deps_sha256(d: &Declared, tracked: &[(String, String, String)]) -> String {
    let test_files: Vec<String> = d
        .claim
        .test
        .as_ref()
        .and_then(|t| t.get("files"))
        .and_then(|f| f.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut text = String::new();
    for (mode, blob, path) in tracked {
        let hit = d
            .claim
            .depends_on
            .iter()
            .any(|p| json::pathspec_matches(p, path))
            || test_files.contains(path);
        if hit {
            text.push_str(&format!("{mode} {blob} {path}\n"));
        }
    }
    json::sha256_hex(text.as_bytes())
}

pub fn markdown(
    plan: &Plan,
    results: &[InputResult],
    s: &Summary,
    per_source: &[(String, usize)],
    duplicates: usize,
) -> String {
    let mut md = String::new();
    md.push_str("# Old versus new behavior\n\n");
    md.push_str(&format!(
        "Old code: `{}`. New code: `{}`.\n\n",
        short(&plan.base),
        short(&plan.head)
    ));
    md.push_str(&format!("**{}**\n\n", headline(s)));
    let sources: Vec<String> = per_source
        .iter()
        .map(|(n, c)| format!("{n}: {c}"))
        .collect();
    md.push_str(&format!(
        "- {} inputs ({}), {} duplicates dropped. Each ran {} times on each version.\n",
        s.total,
        sources.join(", "),
        duplicates,
        plan.config.repeat
    ));
    md.push_str(&format!("- Behaved the same: {}.\n", s.same));
    md.push_str(&format!(
        "- Differed only where a claim said it would: {}.\n",
        s.declared_only
    ));
    md.push_str(&format!(
        "- Differed where no claim said it would: {} ({} differences).\n",
        s.findings, s.undeclared
    ));
    md.push_str(&format!(
        "- Can't tell for some parts, because they changed between runs of the same code: {}.\n",
        s.noisy
    ));
    md.push_str(&format!("- Not compared: {}.\n", s.not_compared));
    md.push_str(&format!(
        "- Compared fully, with no noise: {} (`shown_broadly` needs {}).\n\n",
        s.fully,
        limits::SHOWN_BROADLY_INPUTS
    ));
    section_findings(&mut md, results);
    section_declared(&mut md, plan, results);
    section_noise(&mut md, plan, results);
    section_not_compared(&mut md, results);
    md.push_str("## What this does not show\n\n");
    for line in not_proven(plan, s) {
        md.push_str(&format!("- {line}\n"));
    }
    md
}

fn headline(s: &Summary) -> String {
    if s.undeclared > 0 {
        format!(
            "{} inputs behaved differently in ways no claim declared. Each is a finding.",
            s.findings
        )
    } else if s.not_compared > 0 || s.noisy > 0 {
        "No undeclared difference was seen, but not everything could be compared (below).".into()
    } else {
        format!("Every one of the {} inputs ran on both versions, and nothing differed that a claim did not declare.", s.total)
    }
}

fn section_findings(md: &mut String, results: &[InputResult]) {
    let with: Vec<&InputResult> = results
        .iter()
        .filter(|r| r.count(&Judged::Undeclared) > 0)
        .collect();
    if with.is_empty() {
        return;
    }
    md.push_str("## Findings: differences no claim declared\n\n");
    for r in with.iter().take(50) {
        md.push_str(&format!(
            "### Input `{}` from {}\n\n",
            &r.input.sha256[..12],
            r.input.source
        ));
        md.push_str(&format!(
            "Input: `{}`\n\n",
            json::preview(&r.input.canonical).replace('`', "'")
        ));
        if let Verdict::Compared { judgments, .. } = &r.verdict {
            let undeclared = judgments.iter().filter(|j| j.judged == Judged::Undeclared);
            for j in undeclared.clone().take(limits::REPORT_DIFFS_PER_INPUT) {
                let v = judgment_value(j);
                md.push_str(&format!(
                    "- `{}`: old {} → new {}\n",
                    v["path"].as_str().unwrap_or(""),
                    v["old"],
                    v["new"]
                ));
            }
            let more = undeclared
                .count()
                .saturating_sub(limits::REPORT_DIFFS_PER_INPUT);
            if more > 0 {
                md.push_str(&format!("- …and {more} more (see comparison.json)\n"));
            }
        }
        md.push('\n');
    }
    if with.len() > 50 {
        md.push_str(&format!(
            "…and {} more inputs with findings (see comparison.json).\n\n",
            with.len() - 50
        ));
    }
}

fn section_declared(md: &mut String, plan: &Plan, results: &[InputResult]) {
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for r in results {
        if let Verdict::Compared { judgments, .. } = &r.verdict {
            for j in judgments {
                if let Judged::Declared(ids) = &j.judged {
                    for id in ids {
                        *seen.entry(id.clone()).or_default() += 1;
                    }
                }
            }
        }
    }
    md.push_str("## Claims\n\n");
    if !plan.has_claims {
        md.push_str("The new code has no claims.toml, so every difference is undeclared.\n\n");
    }
    for d in &plan.declared {
        let Some(b) = &d.claim.compare else { continue };
        let state = if d.changed {
            "new or reworded in this change"
        } else {
            "unchanged, so it cannot declare a difference"
        };
        let n = seen.get(&d.claim.id).copied().unwrap_or(0);
        md.push_str(&format!(
            "- `{}` ({state}): \"{}\" Declares these may differ: {}. ",
            d.claim.id,
            d.claim.says,
            if b.declared.is_empty() {
                "nothing".to_string()
            } else {
                b.declared.join(", ")
            }
        ));
        md.push_str(&if d.changed && n == 0 && !b.declared.is_empty() {
            "No input showed any of them; the comparison neither supports nor contradicts it.\n"
                .to_string()
        } else {
            format!("Differences it accounts for: {n}.\n")
        });
    }
    for id in &plan.retired {
        md.push_str(&format!("- `{id}` was removed in this change.\n"));
    }
    md.push('\n');
}

fn section_noise(md: &mut String, plan: &Plan, results: &[InputResult]) {
    md.push_str("## Noise\n\n");
    if let Some(dir) = &plan.outside_config {
        md.push_str(&format!("**The comparison setup came from outside the code** ({}), not from the new commit.\n\n", dir.display()));
    }
    if plan.outside_claims {
        md.push_str("**The claims came from a file outside the code**, so no evidence records were written: they could not match the repo.\n\n");
    }
    if plan.config_changed {
        md.push_str("**behavior.toml changed in this change.** Its harness and noise rules came from the new code; check they still compare what they did.\n\n");
    }
    for r in &plan.rules {
        md.push_str(&format!(
            "- `{}`: {:?}. Reason given: {}\n",
            r.pattern.text(),
            r.action,
            r.reason
        ));
    }
    let mut noisy: BTreeMap<String, usize> = BTreeMap::new();
    for r in results {
        if let Verdict::Compared { noisy_paths, .. } = &r.verdict {
            for p in noisy_paths {
                *noisy.entry(json::path_text(p)).or_default() += 1;
            }
        }
    }
    if !noisy.is_empty() {
        md.push_str("\nParts that changed between runs of the same code, so a difference there can't be judged:\n\n");
        for (path, n) in noisy.iter().take(30) {
            md.push_str(&format!("- `{path}` on {n} inputs\n"));
        }
    }
    md.push('\n');
}

fn section_not_compared(md: &mut String, results: &[InputResult]) {
    let mut why: BTreeMap<String, usize> = BTreeMap::new();
    for r in results {
        if let Verdict::NotCompared(reason) = &r.verdict {
            *why.entry(reason.clone()).or_default() += 1;
        }
    }
    if why.is_empty() {
        return;
    }
    md.push_str("## Not compared\n\n");
    for (reason, n) in why {
        md.push_str(&format!("- {n} inputs: {reason}\n"));
    }
    md.push('\n');
}

pub fn write_text(path: &Path, text: &str) -> Result<String, String> {
    run::write_atomic(path, text.as_bytes())?;
    Ok(json::sha256_hex(text.as_bytes()))
}
