//! `vibecheck claims` and `vibecheck gate`: every claim's state at one
//! commit, from the evidence committed in the repo, as `vibecheck/claims/v1`.
//! States come from the claim graph (the proved functions in
//! `vibecheck-gate-decide`). This module only ever lowers a state, never
//! raises one: a touched claim whose only evidence is its own old test
//! passing reads `old_cases_only`, and any record that cannot be checked
//! keeps the commit from being ready, since it might be one that says broken.

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::claims::{Defined, CLAIMS_FILE};
use crate::evidence::{Valid, RECORD_FILE};
use crate::graph::{evaluate_old_cases, ClaimView, OLD_CASES_MISSING};
use crate::load::{self, claims_file_at, passing_bundles, snapshot, Cache, Found, Snapshot};
use crate::policy::Policy;
use crate::traits::{Fallible, Repo};

pub const SCHEMA: &str = "vibecheck/claims/v1";
pub const OLD_CASES_ONLY: &str = "old_cases_only";
pub const RETIRED: &str = "retired";

/// What one `claims` call found: the JSON, and whether the commit is ready.
pub struct ClaimsReport {
    pub ready: bool,
    pub json: Value,
}

struct Base {
    commit: String,
    snap: Snapshot,
    claims: Vec<Defined>,
}

/// The report for `rev`, about the claims in `claims_file` (a path from the
/// repo root, normally `claims.toml`). `base` defaults to the base the
/// passing run bundle names; with neither, nothing counts as touched or changed.
pub fn claims_report(
    repo: &dyn Repo,
    rev: &str,
    base: Option<&str>,
    claims_file: &str,
    policy: &Policy,
    cache: &Cache,
) -> Fallible<ClaimsReport> {
    let commit = repo
        .resolve(rev)?
        .ok_or_else(|| format!("{rev} names no commit"))?;
    let head = snapshot(repo, &commit)?;
    let mut reasons = Vec::new();
    let claims = read_claims(repo, &head, claims_file, &mut reasons);
    let file_reasons = reasons.len();
    let run = last_run(repo, &head, policy);
    reasons.extend(run.err.clone());
    let base = load_base(repo, base, run.base.as_deref(), claims_file)?;
    let mut found = Found::default();
    load::repo_records(repo, &head, policy, cache, &mut found)?;
    found.set_aside_out_of_date(&claims, &head.code());
    let views = views(repo, &head, policy, &claims, &found);
    let changed = changed_paths(base.as_ref().map(|b| &b.snap), &head);
    let mut out = Vec::new();
    let mut ready = run.state == "pass" && !claims.is_empty();
    // `evaluate` puts each claim's proved state in its view.
    for (c, view) in claims.iter().zip(&views) {
        let one = claim_json(c, view, base.as_ref(), &changed, &found);
        let state_now = one["state"].as_str().unwrap_or_default().to_string();
        if state_now != "holds" {
            ready = false;
            reasons.push(not_ready_line(&c.def.id, &state_now, view));
        }
        out.push(one);
    }
    if !found.cant_tell.is_empty() {
        ready = false;
        for (origin, why) in &found.cant_tell {
            reasons.push(format!(
                "evidence {origin} cannot be checked ({why}); it might be one that says broken"
            ));
        }
    }
    let (why, next) = plain(
        &reasons[..file_reasons],
        run.err.as_deref(),
        &views,
        &out,
        &found,
    );
    let mut flags = flags(&claims, base.as_ref(), &mut out);
    flags.extend(record_flags(&found, base.as_ref()));
    let json = json!({
        "schema": SCHEMA,
        "repo": run.repo,
        "commit": commit,
        "tree_hash": head.tree,
        "base_commit": base.as_ref().map(|b| b.commit.clone()),
        "claims_file": claims_file,
        "gate": {
            "ready": ready,
            "run_bundle": run.state,
            "evidence": run.evidence,
            "reasons": reasons,
            "why": why,
            "next": next,
        },
        "flags": flags,
        "claims": out,
    });
    Ok(ClaimsReport { ready, json })
}

/// The gate's own rule: a claim a valid bundle says holds only for its old
/// cases counts no test evidence at this code.
fn views(
    repo: &dyn Repo,
    head: &Snapshot,
    policy: &Policy,
    claims: &[Defined],
    found: &Found,
) -> Vec<ClaimView> {
    let old_cases = load::old_cases(repo, head, policy);
    let files = head.code();
    evaluate_old_cases(policy, claims, &files, &head.tree, &found.valid, &old_cases).1
}

fn read_claims(
    repo: &dyn Repo,
    head: &Snapshot,
    file: &str,
    reasons: &mut Vec<String>,
) -> Vec<Defined> {
    match claims_file_at(repo, head, file) {
        Ok(Some(c)) if !c.is_empty() => c,
        Ok(Some(_)) => {
            reasons.push(format!(
                "{file} has no claims yet; a change ships once it has one that holds"
            ));
            Vec::new()
        }
        Ok(None) => {
            reasons.push(format!(
                "there is no {file} yet; a change ships once it has a claim that holds"
            ));
            Vec::new()
        }
        Err(e) => {
            reasons.push(format!("{file} does not parse: {e}"));
            Vec::new()
        }
    }
}

fn load_base(
    repo: &dyn Repo,
    asked: Option<&str>,
    from_bundle: Option<&str>,
    claims_file: &str,
) -> Fallible<Option<Base>> {
    let commit = match (asked, from_bundle) {
        (Some(rev), _) => Some(
            repo.resolve(rev)?
                .ok_or_else(|| format!("--base {rev} names no commit"))?,
        ),
        (None, Some(c)) => repo.resolve(c)?,
        (None, None) => None,
    };
    let Some(commit) = commit else {
        return Ok(None);
    };
    let snap = snapshot(repo, &commit)?;
    // A base whose claims do not parse has no claims to compare against.
    let claims = claims_file_at(repo, &snap, claims_file)
        .ok()
        .flatten()
        .unwrap_or_default();
    Ok(Some(Base {
        commit,
        snap,
        claims,
    }))
}

fn changed_paths(base: Option<&Snapshot>, head: &Snapshot) -> Vec<String> {
    let Some(base) = base else {
        return Vec::new();
    };
    let old: BTreeSet<(String, String, String)> = base
        .code()
        .into_iter()
        .map(|e| (e.path, e.mode, e.oid))
        .collect();
    let new: BTreeSet<(String, String, String)> = head
        .code()
        .into_iter()
        .map(|e| (e.path, e.mode, e.oid))
        .collect();
    let paths: BTreeSet<String> = old
        .symmetric_difference(&new)
        .map(|(p, _, _)| p.clone())
        .collect();
    paths.into_iter().collect()
}

fn claim_json(
    c: &Defined,
    view: &ClaimView,
    base: Option<&Base>,
    changed: &[String],
    found: &Found,
) -> Value {
    let base_claim = base.and_then(|b| b.claims.iter().find(|o| o.id() == c.id()));
    let touched_files: Vec<&String> = changed
        .iter()
        .filter(|p| c.covers(p) && !c.def.files().contains(p))
        .collect();
    let touched = !touched_files.is_empty();
    let state = view.state.clone();
    let mut not_proven = view.not_proven.clone();
    if state == OLD_CASES_ONLY {
        let files: Vec<&str> = touched_files.iter().map(|s| s.as_str()).collect();
        let at = if files.is_empty() {
            "the touched files".to_string()
        } else {
            files.join(", ")
        };
        not_proven.push(format!(
            "that new code in {at} keeps it: its test covers only the cases it already had"
        ));
    }
    let prefix = format!("{}/{}/", load::EVIDENCE_DIR, c.id());
    let cant_tell: Vec<Value> = found
        .cant_tell
        .iter()
        .filter(|(o, _)| o.starts_with(&prefix))
        .map(|(o, w)| json!({"path": o, "why": w}))
        .collect();
    let evidence: Vec<Value> = found
        .valid
        .iter()
        .filter(|r| r.claim_id == c.id())
        .map(|r| evidence_json(c, view, r))
        .collect();
    let strengths: Vec<Value> = view
        .counted
        .iter()
        .filter(|r| r.outcome == "holds")
        .filter_map(|r| {
            r.strength
                .as_ref()
                .map(|s| json!({"label": s, "trust": r.trust}))
        })
        .collect();
    json!({
        "id": c.id(),
        "says": c.def.says,
        "claim_sha256": c.claim_sha256,
        "deps_sha256": view.deps_sha256,
        "depends_on": c.def.depends_on,
        "depends_on_is_default": !c.def.narrowed(),
        "needs": c.def.needs,
        "required_strength": c.def.required_strength.as_str(),
        "state": state,
        "strengths": strengths,
        "touched": touched,
        "definition_changed": base_claim.is_some_and(|b| b.claim_sha256 != c.claim_sha256),
        "evidence": evidence,
        "cant_tell": cant_tell,
        "not_proven": not_proven,
    })
}

fn evidence_json(c: &Defined, view: &ClaimView, r: &Valid) -> Value {
    let counted = view.counted.iter().any(|x| x.record == r.record_sha256);
    let why_not = if counted {
        None
    } else if r.claim_sha256 != c.claim_sha256 {
        Some("stale: written for another version of the claim")
    } else if r.deps_sha256 != view.deps_sha256 {
        Some("stale: written for other versions of the files it depends on")
    } else {
        Some(
            "not counted: it does not meet what this claim asks here (trust, tree or test command)",
        )
    };
    json!({
        "path": r.origin,
        "record_sha256": r.record_sha256,
        "kind": r.kind,
        "outcome": r.outcome.as_str(),
        "strength": r.strength.map(|s| s.as_str()),
        "trust": r.trust.as_str(),
        "counted": counted,
        "why_not": why_not,
    })
}

/// Whether a bundle error says only that runs here failed or were for
/// other code, which the gate's "last run of this code" line already says.
fn only_failed_runs(e: &str) -> bool {
    let Some(list) = e
        .strip_prefix("no valid passing run bundle for this tree (")
        .and_then(|r| r.strip_suffix(')'))
    else {
        return false;
    };
    list.split("; ").all(|one| {
        one.ends_with(": its result is fail") || one.ends_with(": it attests a different tree")
    })
}

/// The passing run of this tree, or why there is none.
struct LastRun {
    /// pass, fail or missing.
    state: &'static str,
    evidence: Option<Value>,
    base: Option<String>,
    repo: Option<String>,
    err: Option<String>,
}

fn last_run(repo: &dyn Repo, head: &Snapshot, policy: &Policy) -> LastRun {
    match passing_bundles(repo, head, policy).map(|mut v| v.remove(0)) {
        Ok(b) => LastRun {
            state: "pass",
            evidence: b
                .claims
                .as_ref()
                .and_then(|c| c.evidence)
                .map(|e| serde_json::to_value(e).unwrap_or(Value::Null)),
            base: Some(b.subject.base_commit.clone()),
            repo: Some(b.subject.repo.clone()),
            err: None,
        },
        Err(e) => LastRun {
            state: if e.contains("no run bundle is committed") {
                "missing"
            } else {
                "fail"
            },
            evidence: None,
            base: None,
            repo: None,
            err: Some(e),
        },
    }
}

/// What people read under NOT READY: what `reasons` says, in plain words,
/// and the steps that clear it. `reasons` keeps every detail for --json.
fn plain(
    file_reasons: &[String],
    bundle_err: Option<&str>,
    views: &[ClaimView],
    claims: &[Value],
    found: &Found,
) -> (Vec<String>, Vec<String>) {
    let mut why = file_reasons.to_vec();
    let mut next = Vec::new();
    let mut broken = false;
    for (view, c) in views.iter().zip(claims) {
        let state = c["state"].as_str().unwrap_or_default();
        if state == "holds" {
            continue;
        }
        broken |= state == "broken";
        let (line, step) = plain_line(&view.id, state, view);
        why.push(line);
        next.extend(step);
    }
    for (origin, what) in &found.cant_tell {
        why.push(format!(
            "a record cannot be checked ({what}), so it might be one that says broken: {origin}"
        ));
    }
    match bundle_err {
        Some(e) if e.contains("no run bundle is committed") => {
            next.push("run vibecheck on this commit".into());
        }
        Some(e) => {
            if !only_failed_runs(e) {
                why.push(format!("a run's record here does not check out: {e}"));
            }
            // A broken claim already says why the run failed and what to fix.
            if !broken {
                next.push(
                    "vibecheck explain says why the last run failed; fix that and run \
                     vibecheck again"
                        .into(),
                );
            }
        }
        None => {}
    }
    let mut seen = Vec::new();
    next.retain(|n| {
        let new = !seen.contains(n);
        seen.push(n.clone());
        new
    });
    (why, next)
}

/// One claim in the way, in plain words, and the step that clears it.
fn plain_line(id: &str, state: &str, view: &ClaimView) -> (String, Option<String>) {
    match state {
        "broken" => {
            let mut how: Vec<&str> = Vec::new();
            for c in view.counted.iter().filter(|c| c.outcome == "broken") {
                let one = match c.kind.as_str() {
                    "test" => "a test of it fails on this code",
                    "review" => "a deliberate break got past its test",
                    "probe" | "runtime" => "the running app contradicts it",
                    "comparison" => "old and new code differ where it says they may not",
                    _ => "a record says it does not hold",
                };
                if !how.contains(&one) {
                    how.push(one);
                }
            }
            if how.is_empty() {
                how.push("a record says it does not hold");
            }
            (
                format!("{id} is broken: {}", how.join(", and ")),
                Some("fix the code and run vibecheck again".into()),
            )
        }
        OLD_CASES_ONLY => (
            format!(
                "{id} holds only for the test cases it already had, and this change touched \
                 code it depends on"
            ),
            Some(format!(
                "add a test case to {id}'s test that covers the change, and run vibecheck again"
            )),
        ),
        "weak" => weak_line(id, view),
        "stale" | "unproven" if view.live_only => (
            format!(
                "{id} is shown only by the running app, and there is no live-use record of \
                 this exact code"
            ),
            Some(format!(
                "running vibecheck again cannot show {id}: give it a test, or add \
                 vibecheck-runtime records from the app running this code"
            )),
        ),
        "stale" => (
            format!("{id} has records only for another version of it or its code"),
            Some("run vibecheck again".into()),
        ),
        "unproven" => (
            format!("{id} has no record yet"),
            Some("run vibecheck again".into()),
        ),
        _ => (not_ready_line(id, state, view), None),
    }
}

/// A claim short of a label: what it still needs, and how to get it.
fn weak_line(id: &str, view: &ClaimView) -> (String, Option<String>) {
    // Each missing label is "evidence that …, at least <trust>",
    // sometimes followed by "; " and the way to reach it.
    let mut needs = Vec::new();
    let mut ways = Vec::new();
    for m in view
        .missing
        .iter()
        .filter(|m| m.as_str() != OLD_CASES_MISSING)
    {
        let (need, way) = m.split_once("; ").unwrap_or((m.as_str(), ""));
        needs.push(need.to_string());
        if !way.is_empty() {
            ways.push(way.to_string());
        }
    }
    let step = if !ways.is_empty() {
        Some(ways.join("; "))
    } else if view.missing.iter().any(|m| m.contains("(shown)")) {
        // Its shown record is for another wording of the claim or
        // its code, and later runs only check it.
        let submit = if view.trust_needed == "self-signed" {
            ""
        } else {
            ", then vibecheck submit"
        };
        Some(format!(
            "show {id} again: run vibecheck verify --base <a commit from before the \
                 claim existed>, where its test fails{submit}"
        ))
    } else if view.missing.iter().any(|m| m.contains("(reviewed)")) {
        Some("run vibecheck review".into())
    } else {
        None
    };
    (format!("{id} still needs {}", needs.join("; ")), step)
}

fn not_ready_line(id: &str, state: &str, view: &ClaimView) -> String {
    let what = match state {
        OLD_CASES_ONLY => "holds for its old cases only; the change touched code it depends on, \
                           and only its own old test vouches for it"
            .to_string(),
        "weak" => format!("is weak; still needs {}", view.missing.join("; ")),
        "broken" => format!("is broken; needs {}", view.missing.join("; ")),
        "stale" => "is stale: its evidence is for another version of it or its code".into(),
        "unproven" => "is unproven: it has no evidence".into(),
        "blocked" => format!("is blocked; needs {}", view.missing.join("; ")),
        other => format!("is {other}"),
    };
    format!("claim {id} {what}")
}

/// Removed claims (listed as retired, nothing counted) and every changed
/// definition. Flags never change readiness; retired records and
/// unreadable out-of-date ones are flagged too.
fn flags(claims: &[Defined], base: Option<&Base>, out: &mut Vec<Value>) -> Vec<String> {
    let Some(base) = base else {
        return Vec::new();
    };
    let mut flags = Vec::new();
    for b in &base.claims {
        match claims.iter().find(|c| c.id() == b.id()) {
            None => {
                flags.push(format!("claim {} was removed: \"{}\"", b.id(), b.def.says));
                out.push(json!({
                    "id": b.id(), "says": b.def.says, "claim_sha256": b.claim_sha256,
                    "state": RETIRED, "strengths": [], "evidence": [], "cant_tell": [],
                    "not_proven": [],
                }));
            }
            Some(c) if c.claim_sha256 != b.claim_sha256 => {
                flags.push(format!("claim {}'s definition changed", c.id()));
            }
            Some(_) => {}
        }
    }
    flags
}

/// Each record this change retires, and each unreadable one set aside as
/// out of date.
fn record_flags(found: &Found, base: Option<&Base>) -> Vec<String> {
    let mut flags = Vec::new();
    for r in &found.retired {
        let was_live =
            base.is_some_and(|b| b.snap.get(&format!("{}/{RECORD_FILE}", r.was)).is_some());
        if was_live {
            flags.push(r.line());
        }
    }
    for (origin, why) in &found.out_of_date {
        flags.push(format!(
            "evidence {origin} cannot be checked ({why}); it says it was made for other code \
             or another wording of its claim, so it counts as out of date"
        ));
    }
    flags
}

/// One line per claim with its state, and the records behind it.
fn claim_lines(v: &Value) -> String {
    let mut out = String::new();
    for c in v["claims"].as_array().into_iter().flatten() {
        let labels: Vec<String> = c["strengths"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| {
                format!(
                    "{} ({})",
                    s["label"].as_str().unwrap_or_default(),
                    s["trust"].as_str().unwrap_or_default()
                )
            })
            .collect();
        out.push_str(&format!(
            "  {:<15} {}: {}\n",
            c["state"].as_str().unwrap_or_default().replace('_', " "),
            c["id"].as_str().unwrap_or_default(),
            c["says"].as_str().unwrap_or_default()
        ));
        if !labels.is_empty() {
            out.push_str(&format!(
                "                  records: {}\n",
                labels.join(", ")
            ));
        }
    }
    out
}

/// The report in plain words, for people. `gate` heads it with READY or
/// NOT READY; `vibecheck claims` lists the claims and decides nothing.
pub fn text(v: &Value, gate: bool) -> String {
    let g = &v["gate"];
    let commit = v["commit"].as_str().unwrap_or_default();
    let claims = v["claims"].as_array().map_or(0, Vec::len);
    let mut out = String::new();
    if gate {
        out.push_str(&format!(
            "{} at {}\n",
            if g["ready"] == true {
                "READY"
            } else {
                "NOT READY"
            },
            commit.get(..12).unwrap_or(commit)
        ));
    } else if claims == 0 {
        return "No claims yet. Add one with your next change.\n".to_string();
    }
    let file = v["claims_file"].as_str().unwrap_or(CLAIMS_FILE);
    if file != CLAIMS_FILE {
        out.push_str(&format!("claims from: {file}\n"));
    }
    if gate {
        out.push_str(&format!(
            "last run of this code: {}\n",
            match g["run_bundle"].as_str().unwrap_or_default() {
                "pass" => "PASSED",
                "fail" => "FAILED",
                "missing" => "NOT RUN",
                other => other,
            }
        ));
    }
    out.push_str(&claim_lines(v));
    let lines = |k: &str| -> Vec<Value> {
        if gate {
            g[k].as_array().cloned().unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    let why = lines("why");
    if !why.is_empty() {
        out.push_str("why not ready:\n");
    }
    for r in why {
        out.push_str(&format!("  - {}\n", r.as_str().unwrap_or_default()));
    }
    for n in lines("next") {
        out.push_str(&format!("next: {}\n", n.as_str().unwrap_or_default()));
    }
    for f in v["flags"].as_array().into_iter().flatten() {
        out.push_str(&format!("flag: {}\n", f.as_str().unwrap_or_default()));
    }
    if claims > 0 {
        out.push_str("not proven: that each claim's test checks what its sentence says\n");
    }
    out
}
