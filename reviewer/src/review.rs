//! `vibecheck review`: attack the evidence a change brings, and write what
//! happened as signed `review` evidence records (contract 2) plus a signed
//! review report for people.

use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use serde_json::{json, Value};
use vibecheck_core::bundle::canonical_bytes;
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::flow::evidence_add::{self, AddArgs};
use vibecheck_core::flow::{
    cache_dir, ensure_signing_key, internal, random_suffix, stopped, Exit, Stop, EXIT_FAIL,
    EXIT_PASS,
};
use vibecheck_core::keys::{encode_public_key, key_id, sign};
use vibecheck_core::traits::World;

use crate::classify::RunVerdict;
use crate::findings::{collect, weak_id};
use crate::plan::{plan, timestamp, Plan, ReviewArgs};
use crate::probe::{self, Probed, Target};
use crate::record::{self, ReviewBody, RECORD_FILE};
use crate::report::{
    apply_answers, carry_forward, earlier_findings, Finding, Kind, Status, REPORT_FILE,
    REPORT_SCHEMA,
};
use crate::work::Scratch;

pub const TOOL: &str = concat!("vibecheck-reviewer ", env!("CARGO_PKG_VERSION"));

pub fn run(w: &World, args: &ReviewArgs) -> Exit {
    match review(w, args) {
        Ok(exit) => exit,
        Err(_) if w.proc.interrupted() => stopped(w, &Stop::Interrupted),
        Err(stop) => stopped(w, &stop),
    }
}

fn review(w: &World, args: &ReviewArgs) -> Result<Exit, Stop> {
    let suffix = random_suffix(w)?;
    let dir = cache_dir(w)?.join("review-scratch").join(&suffix);
    w.fs.create_dir_all(&dir).map_err(internal)?;
    let mut scratch = Scratch {
        dir,
        next: 0,
        stamped: 0,
    };
    let result = plan(w, args, &mut scratch, &suffix).and_then(|mut p| {
        p.guide = crate::plan::guide(w, &mut scratch, args, &p)?;
        let r = with_plan(w, args, &mut scratch, &p);
        if r.is_err() && w.fs.exists(&p.staging).unwrap_or(false) {
            tidy(w, &p.staging);
        }
        r
    });
    tidy(w, &scratch.dir);
    result
}

fn tidy(w: &World, dir: &Path) {
    if let Err(e) = w.fs.remove_dir_all(dir) {
        w.proc.stderr_line(&format!(
            "vibecheck review: warning: could not remove {}: {e}",
            dir.display()
        ));
    }
}

fn with_plan(w: &World, args: &ReviewArgs, s: &mut Scratch, plan: &Plan) -> Result<Exit, Stop> {
    if args.packet {
        return Ok(Exit {
            code: EXIT_PASS,
            stdout: crate::packet::render(w, s, plan)?,
        });
    }
    let (key, _) = ensure_signing_key(w)?;
    w.fs.create_dir_all(&plan.staging).map_err(internal)?;
    let worktree = cache_dir(w)?.join("worktrees").join(format!(
        "vibecheck-review-{}-{}",
        &plan.head[..12],
        plan.suffix
    ));
    w.proc.stderr_line(&format!(
        "vibecheck review: reviewing {} on a clean copy in {}",
        change_name(w, plan),
        worktree.display()
    ));
    w.git
        .worktree_add_detached(&plan.repo, &worktree, &plan.head)
        .map_err(|e| Stop::Internal(format!("cannot create the review worktree: {e}")))?;
    let probed = probe::run(w, s, plan, &worktree, args.max_mutants);
    if args.keep_worktree {
        w.proc.stderr_line(&format!(
            "vibecheck review: kept worktree at {}",
            worktree.display()
        ));
    } else if let Err(e) = w.git.worktree_remove(&plan.repo, &worktree) {
        w.proc.stderr_line(&format!(
            "vibecheck review: could not remove worktree at {}: {e}",
            worktree.display()
        ));
    }
    let probed = probed?;
    let mut findings = collect(plan, &probed);
    carry_forward(
        &mut findings,
        &earlier(w, s, plan),
        &|id| killed_log(&probed, id),
        &|e| makeable_at_head(w, plan, e),
    );
    let unused = apply_answers(&mut findings, &plan.answers);
    let rows = write_records(w, plan, &probed, &key)?;
    let report = report_value(w, plan, &probed, &findings, &rows, &unused)?;
    w.fs.write_atomic(
        &plan.staging.join(REPORT_FILE),
        &signed(report, &key)?,
        false,
    )
    .map_err(internal)?;
    publish(w, plan)?;
    let stored = if args.out.is_none() && commit(w, plan) {
        add_records(w, plan, &rows)
    } else {
        Vec::new()
    };
    let blocking = findings
        .iter()
        .any(|f| f.blocking && f.status == Status::Open);
    Ok(Exit {
        code: if blocking { EXIT_FAIL } else { EXIT_PASS },
        stdout: format!("{}{}", summary(w, plan, &rows, &findings), stored.concat()),
    })
}

/// The latest earlier review on this line of history, for its open findings.
fn earlier(w: &World, s: &mut Scratch, plan: &Plan) -> Vec<crate::report::Earlier> {
    let cmd = format!("git rev-list --max-count=200 {}", plan.head);
    let Ok(out) = crate::work::command(w, s, &plan.repo, &cmd) else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&out);
    for commit in text.lines().skip(1) {
        let path = plan
            .repo
            .join(".vibecheck/review")
            .join(commit)
            .join(REPORT_FILE);
        if let Ok(bytes) = w.fs.read(&path, crate::limits::MAX_REVIEW_BYTES) {
            if let Ok(v) = serde_json::from_slice::<Value>(&bytes) {
                return earlier_findings(&v);
            }
        }
    }
    Vec::new()
}

/// Whether some line of the finding's file at the head commit still gives
/// its break. Unsure (no claim or path named, the file unreadable) counts
/// as makeable, so the finding stays open.
fn makeable_at_head(w: &World, plan: &Plan, e: &crate::report::Earlier) -> bool {
    let (Some(claim), Some(path)) = (&e.claim, &e.path) else {
        return true;
    };
    let Some(lang) = crate::mutate::lang_of(path) else {
        return true;
    };
    let text = match w.git.read_file_at(
        &plan.repo,
        &plan.head,
        path,
        crate::limits::MAX_SOURCE_BYTES,
    ) {
        Ok(Some(bytes)) => match String::from_utf8(bytes) {
            Ok(t) => t,
            Err(_) => return true,
        },
        Ok(None) => return false,
        Err(_) => return true,
    };
    text.lines().any(|line| {
        crate::mutate::line_mutants(lang, line)
            .into_iter()
            .any(|(operator, after)| {
                let m = crate::mutate::Mutant {
                    file: path.clone(),
                    line: 0,
                    operator,
                    before: line.to_string(),
                    after,
                };
                weak_id(claim, &m) == e.id
            })
    })
}

/// A log from this run in which the break behind an earlier weak-test
/// finding was killed, if this run tried that break again.
fn killed_log(probed: &Probed, id: &str) -> Option<String> {
    probed.targets.iter().find_map(|t| {
        t.results.iter().find_map(|(m, r)| {
            (r.result == RunVerdict::Killed && weak_id(&t.claim.id, m) == id)
                .then(|| format!("evidence/{}/{}", t.claim.id, r.log_path))
        })
    })
}

/// One row per claim reviewed, for the report and the summary.
pub struct Row {
    pub id: String,
    pub label: String,
    pub outcome: &'static str,
    pub strength: Option<&'static str>,
    pub record: Option<(String, String)>,
}

/// The `not_proven` lines a review record adds beyond the contract's minimum:
/// where the breaks went, and what the author or the change left out.
fn extra_not_proven(plan: &Plan, claim: &crate::claims::Claim) -> Vec<String> {
    let mut extra =
        vec!["breaks only in lines this change added, never in code it left alone".to_string()];
    if plan.kept(claim) {
        extra.push(format!(
            "anything about the claim's code outside what this change touched ({}); it is a kept claim, attacked only there",
            plan.touched(claim).join(", ")
        ));
    }
    if let Some(r) = &claim.review {
        extra.push(format!(
            "anything about code outside [claim.review] mutate ({}), which the author chose to leave out",
            r.mutate.join(", ")
        ));
    }
    if claim.narrowed() {
        extra.push("that depends_on lists everything it depends on".into());
    }
    let removed: Vec<String> = plan
        .files
        .iter()
        .filter(|f| {
            f.removed > 0 && f.unreadable.is_none() && crate::claims::covers(claim, &f.path)
        })
        .filter(|f| {
            crate::mutate::lang_of(&f.path).is_some() && !crate::mutate::is_test_path(&f.path)
        })
        .map(|f| format!("{} in {}", f.removed, f.path))
        .collect();
    if !removed.is_empty() {
        extra.push(format!(
            "that the lines this change removed ({}) were safe to remove; removals are never broken",
            removed.join(", ")
        ));
    }
    extra
}

fn write_records(
    w: &World,
    plan: &Plan,
    probed: &Probed,
    key: &SigningKey,
) -> Result<Vec<Row>, Stop> {
    let mut rows = Vec::new();
    for t in &probed.targets {
        if !t.probed() {
            rows.push(unprobed_row(t));
            continue;
        }
        if !t.edited.is_empty() {
            rows.push(edited_row(t));
            continue;
        }
        let body = body(plan, t);
        let (outcome, strength) = record::outcome(&body);
        let dir = t.dir(&plan.staging);
        let mut logs = vec![log_entry(w, &dir, "logs/clean.log")?];
        if let Some(b) = &plan.author_bundle {
            w.fs.write_atomic(&dir.join(record::AUTHOR_BUNDLE_LOG), b, false)
                .map_err(internal)?;
            logs.push(log_entry(w, &dir, record::AUTHOR_BUNDLE_LOG)?);
        }
        for (_, r) in &t.results {
            logs.push((r.log_path.clone(), r.log_sha256.clone()));
            let patch = r
                .log_path
                .replace("logs/", "patches/")
                .replace(".log", ".patch");
            logs.push(log_entry(w, &dir, &patch)?);
        }
        let mut extra = extra_not_proven(plan, &t.claim);
        if t.exit_only {
            extra.push(vibecheck_core::evidence::NP_EXIT_ONLY.to_string());
        }
        if plan.signed_in.is_some() {
            extra.push(vibecheck_core::session::NOT_PROVEN_PEOPLE.to_string());
            extra.push(vibecheck_core::session::NOT_PROVEN_WINDOW.to_string());
        }
        let mut unsigned = record::unsigned_record(
            json!({ "id": t.claim.id, "claim_sha256": t.claim_sha256, "says": t.claim.says }),
            json!({ "repo": plan.repo_url, "commit": plan.head, "tree_hash": plan.tree,
                    "base_commit": plan.base, "deps_sha256": t.deps_sha256 }),
            json!({ "role": "reviewer", "tool": TOOL, "session": plan.reviewer_session }),
            &timestamp(w)?,
            &body,
            logs,
            &extra,
        )
        .map_err(internal)?;
        vibecheck_core::session::attach(&mut unsigned, plan.signed_in.as_ref())
            .map_err(internal)?;
        let bytes = signed(unsigned, key)?;
        w.fs.write_atomic(&dir.join(RECORD_FILE), &bytes, false)
            .map_err(internal)?;
        rows.push(Row {
            id: t.claim.id.clone(),
            label: label(t),
            outcome: outcome.as_str(),
            strength,
            record: Some((
                format!("evidence/{}/{RECORD_FILE}", t.claim.id),
                sha256_hex(&bytes),
            )),
        });
    }
    Ok(rows)
}

fn unprobed_row(t: &Target) -> Row {
    let why = if t.claim.test.is_some() {
        "its test did not pass as committed"
    } else {
        "it has no test"
    };
    Row {
        id: t.claim.id.clone(),
        label: format!("not reviewed: {why}"),
        outcome: "none",
        strength: None,
        record: None,
    }
}

/// A kept claim whose test this change edited gets no record: its sentence
/// promises what the base's test checked, and breaks the edited test
/// noticed say nothing about that.
fn edited_row(t: &Target) -> Row {
    Row {
        id: t.claim.id.clone(),
        label: "not judged, because this change edited its test".into(),
        outcome: "none",
        strength: None,
        record: None,
    }
}

fn body(plan: &Plan, t: &Target) -> ReviewBody {
    let reviewer_notes = plan
        .readings
        .iter()
        .filter(|r| r.claim == t.claim.id)
        .map(|r| {
            let verb = if r.matches {
                "judged that the test checks the sentence"
            } else {
                "judged that the test does not check the sentence"
            };
            format!("a second reader {verb}: {}", r.why.trim())
        })
        .collect();
    ReviewBody {
        mutants: t.results.iter().map(|(_, r)| r.clone()).collect(),
        author_session: plan.author_session.clone(),
        reviewer_session: plan.reviewer_session.clone(),
        same_session: plan.same_session(),
        reviewer_notes,
        clean: t
            .clean
            .as_ref()
            .filter(|_| record::STATES_RUNS)
            .map(|c| record::CleanRun {
                exit_code: c.outcome.exit_code,
                timed_out: c.outcome.timed_out,
                log_path: "logs/clean.log".into(),
                log_sha256: c.log_sha256.clone(),
            }),
        author_bundle: plan.author_bundle.as_ref().map(|b| record::LogRef {
            log_path: record::AUTHOR_BUNDLE_LOG.into(),
            log_sha256: sha256_hex(b),
        }),
        guide: plan.guide.clone(),
    }
}

fn log_entry(w: &World, dir: &Path, rel: &str) -> Result<(String, String), Stop> {
    let bytes =
        w.fs.read(&dir.join(rel), vibecheck_core::limits::MAX_LOG_READ_BYTES)
            .map_err(internal)?;
    Ok((rel.to_string(), sha256_hex(&bytes)))
}

/// "the tests caught 7 of 9 breaks (1 more could not be judged)"
pub fn label(t: &Target) -> String {
    let count = |v: RunVerdict| t.results.iter().filter(|(_, r)| r.result == v).count();
    let (killed, survived) = (count(RunVerdict::Killed), count(RunVerdict::Survived));
    let unjudged = t.results.len() - killed - survived;
    if t.results.is_empty() {
        return "no break fell in code it depends on".into();
    }
    let mut s = format!("the tests caught {killed} of {} breaks", killed + survived);
    if unjudged > 0 {
        s.push_str(&format!(" ({unjudged} more could not be judged)"));
    }
    s
}

fn report_value(
    w: &World,
    plan: &Plan,
    probed: &Probed,
    findings: &[Finding],
    rows: &[Row],
    unused: &[String],
) -> Result<Value, Stop> {
    let claims: Vec<Value> = rows
        .iter()
        .map(|r| json!({ "id": r.id, "label": r.label, "outcome": r.outcome, "strength": r.strength,
                          "record_path": r.record.as_ref().map(|x| &x.0), "record_sha256": r.record.as_ref().map(|x| &x.1) }))
        .collect();
    let mut not_shown = vec![
        "that the breaks tried are the ones that matter: they are simple one-line edits of lines this change added".to_string(),
        "anything about claims this change did not add or reword; they were not attacked".to_string(),
        "that a second reader's judgment, when given, is right; it is self-reported".to_string(),
    ];
    for (path, why) in &probed.candidates.skipped {
        not_shown.push(format!("{path}: not broken on purpose ({why})"));
    }
    Ok(json!({
        "schema": REPORT_SCHEMA,
        "subject": { "repo": plan.repo_url, "commit": plan.head, "tree_hash": plan.tree, "base_commit": plan.base },
        "produced_by": { "role": "reviewer", "tool": TOOL, "session": plan.reviewer_session },
        "author_session": plan.author_session,
        "same_session": plan.same_session(),
        "started_at": plan.started_at,
        "produced_at": timestamp(w)?,
        "claims": claims,
        "breaks": { "possible": probed.candidates.mutants.len(), "possible_truncated": probed.candidates.truncated,
                    "picked": probed.sampled.len(), "not_run": probed.not_tried.len() },
        "findings": serde_json::to_value(findings).map_err(|e| internal(e.to_string()))?,
        "unused_answers": unused,
        "not_shown": not_shown,
        "counts_for_gate": false,
    }))
}

/// Signs with the contract's one envelope and returns the file bytes.
pub fn signed(mut v: Value, key: &SigningKey) -> Result<Vec<u8>, Stop> {
    let unsigned = canonical_bytes(&v).map_err(internal)?;
    let public = key.verifying_key();
    v["signature"] = json!({
        "alg": "ed25519",
        "key_id": key_id(&public),
        "public_key": encode_public_key(&public).trim_end(),
        "sig": sign(key, &unsigned),
    });
    let mut bytes = canonical_bytes(&v).map_err(internal)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Moves the finished review into place whole, replacing an earlier one.
fn publish(w: &World, plan: &Plan) -> Result<(), Stop> {
    let trash = plan
        .staging
        .with_file_name(format!(".review-trash-{}", plan.suffix));
    let had = w.fs.exists(&plan.out_dir).map_err(internal)?;
    if had {
        w.fs.rename(&plan.out_dir, &trash).map_err(internal)?;
    }
    w.fs.rename(&plan.staging, &plan.out_dir)
        .map_err(internal)?;
    if had {
        tidy(w, &trash);
    }
    Ok(())
}

/// Commits the review next to the code, like `verify`'s proof, unless its
/// logs hold a value of a variable the tests were not given.
fn commit(w: &World, plan: &Plan) -> bool {
    let leaked = leaked(w, plan);
    if !leaked.is_empty() {
        w.proc.stderr_line(&format!(
            "vibecheck review: warning: not committed; the logs contain the value of {}",
            leaked.join(", ")
        ));
        return false;
    }
    let message = format!("vibecheck review for {}", &plan.head[..12]);
    match w
        .git
        .commit_proof(&plan.repo, std::slice::from_ref(&plan.out_dir), &message)
    {
        Ok(_) => true,
        Err(e) => {
            w.proc
                .stderr_line(&format!("vibecheck review: warning: not committed: {e}"));
            false
        }
    }
}

/// Hands each claim's signed record to `vibecheck evidence add`, which checks
/// it again (signature, log hashes, recomputed outcome, claim wording at HEAD)
/// and stores and commits it where `vibecheck claims` and `gate` read it.
/// Returns what it said, one claim at a time; a refusal is reported, never
/// retried or worked around, and leaves the record only in the review.
fn add_records(w: &World, plan: &Plan, rows: &[Row]) -> Vec<String> {
    let mut out = Vec::new();
    for r in rows.iter().filter(|r| r.record.is_some()) {
        let dir = plan.out_dir.join("evidence").join(&r.id);
        let args = AddArgs {
            record: dir,
            claims_file: vibecheck_core::claims::CLAIMS_FILE.into(),
        };
        let exit = evidence_add::run(w, &args);
        let said = exit.stdout.lines().next().unwrap_or("").trim().to_string();
        if exit.code != EXIT_PASS {
            out.push(format!(
                "{}: the review's record was refused ({said}); it is only in the report folder\n",
                r.id
            ));
        }
    }
    if out.is_empty() && rows.iter().any(|r| r.record.is_some()) {
        out.push("Review committed.\n".to_string());
    }
    out
}

fn leaked(w: &World, plan: &Plan) -> Vec<String> {
    let passed: Vec<&String> = plan.env.iter().map(|(k, _)| k).collect();
    let watched: Vec<(String, String)> = w
        .proc
        .env_vars()
        .into_iter()
        .filter(|(k, v)| !passed.contains(&k) && v.len() >= 12 && !v.starts_with('/'))
        .collect();
    let mut found = Vec::new();
    for t in &plan.targets() {
        let dir: PathBuf = plan.out_dir.join("evidence").join(&t.id).join("logs");
        let names = ["clean.log".to_string()]
            .into_iter()
            .chain((1..=crate::limits::MAX_MUTANTS).map(|n| format!("m{n:03}.log")));
        for name in names {
            let Ok(log) =
                w.fs.read(&dir.join(name), vibecheck_core::limits::MAX_LOG_READ_BYTES)
            else {
                continue;
            };
            for (k, v) in &watched {
                if !found.contains(k) && log.windows(v.len()).any(|x| x == v.as_bytes()) {
                    found.push(k.clone());
                }
            }
        }
    }
    found
}

/// The open blocking finding a review leads with: a test from before the
/// change that fails now, then a break the tests missed, then the rest.
fn headline(findings: &[Finding]) -> Option<&Finding> {
    let rank = |k: Kind| match k {
        Kind::BaseTestFails => 0,
        Kind::WeakTest => 1,
        Kind::BaselineFailed => 2,
        Kind::ReadingMismatch => 3,
        Kind::SelfReview => 4,
        _ => 5,
    };
    findings
        .iter()
        .filter(|f| f.blocking && f.status == Status::Open)
        .min_by_key(|f| rank(f.kind))
}

/// The line that leads a review when a finding blocks it.
fn blocks_line(f: &Finding, findings: &[Finding]) -> String {
    let more = findings
        .iter()
        .filter(|g| g.blocking && g.status == Status::Open)
        .count()
        - 1;
    let more = match more {
        0 => String::new(),
        1 => " (and 1 more below)".to_string(),
        n => format!(" (and {n} more below)"),
    };
    format!("BLOCKS: {}{more}\n", f.says)
}

/// The person's change, not a commit of vibecheck's own on top of it.
fn change_name(w: &World, plan: &Plan) -> String {
    vibecheck_core::flow::change_of(w, &plan.repo, &plan.head)
        .ok()
        .and_then(|line| line.last().map(vibecheck_core::flow::change_name))
        .unwrap_or_else(|| plan.head[..7].to_string())
}

/// The lines under the findings count, one per finding except the BLOCKS
/// line's, with new code no claim tests gathered into one note. Each comes
/// with whether it is still open.
fn finding_lines(findings: &[Finding], lead: Option<&Finding>) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    // Code no claim tests is one note, not one sentence per file.
    let untested: Vec<&str> = findings
        .iter()
        .filter(|f| f.kind == Kind::UncoveredChange && f.status == Status::Open)
        .filter_map(|f| f.path.as_deref())
        .collect();
    if !untested.is_empty() {
        let files = if untested.len() == 1 {
            "1 file".to_string()
        } else {
            format!("{} files", untested.len())
        };
        out.push((
            true,
            format!(
                "   Note: no claim tests the new code in {files}: {}\n",
                untested.join(", ")
            ),
        ));
    }
    for f in findings {
        if f.kind == Kind::UncoveredChange && f.status == Status::Open && f.path.is_some() {
            continue;
        }
        if lead.is_some_and(|l| std::ptr::eq(l, f)) {
            continue;
        }
        let open = f.status == Status::Open;
        let mark = if f.blocking && open { "!" } else { " " };
        let closed = if open {
            String::new()
        } else {
            format!("({}) ", f.status.plain())
        };
        out.push((open, format!(" {mark} {closed}{}\n", f.says)));
    }
    out
}

/// "findings: 4, one of them the BLOCKS line above", counting what is
/// shown, with how many are still open only when some are not.
fn findings_line(lines: &[(bool, String)], led: bool) -> String {
    let lead = usize::from(led);
    let open = lines.iter().filter(|(o, _)| *o).count() + lead;
    let shown = lines.len() + lead;
    let mut s = format!("findings: {shown}");
    if open < shown {
        s.push_str(&format!(", {open} open"));
    }
    if led {
        s.push_str(", one of them the BLOCKS line above");
    }
    s.push('\n');
    s
}

fn summary(w: &World, plan: &Plan, rows: &[Row], findings: &[Finding]) -> String {
    let mut s = format!("vibecheck review of {}\n", change_name(w, plan));
    let lead = headline(findings);
    if let Some(f) = lead {
        s.push_str(&blocks_line(f, findings));
    }
    if rows.is_empty() {
        s.push_str("  nothing to review: this change adds no claims and touches no claimed code\n");
    }
    for r in rows {
        let verdict = match (r.outcome, r.strength) {
            ("none", _) => String::new(),
            (o, Some(x)) => format!(": {o}, {x}"),
            (o, None) => format!(": {o}"),
        };
        s.push_str(&format!("  {}: {}{verdict}\n", r.id, r.label));
    }
    let lines = finding_lines(findings, lead);
    s.push_str(&findings_line(&lines, lead.is_some()));
    for (_, line) in &lines {
        s.push_str(line);
    }
    s.push_str(&format!(
        "report: {}\n",
        plan.out_dir.join(REPORT_FILE).display()
    ));
    s
}
