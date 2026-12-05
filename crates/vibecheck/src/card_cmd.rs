//! `vibecheck card`: one card per change. What the change promises, every
//! kind of evidence each promise has at this commit, how the other promises
//! stand, what to look at, and what nothing shows. Every line comes from a
//! record that was checked here: the run (re-checked as `vibecheck <commit>`
//! does) and the claims report (the gate's shared checker). A kind of
//! evidence with no record says so; nothing is filled in.

use std::path::Path;

use serde_json::Value;
use vibecheck_core::bundle::{failed_before, holds, succeeded, Attestation};
use vibecheck_core::flow::evidence::{gather, short, Reach};
use vibecheck_core::flow::lookup::open;
use vibecheck_core::flow::show::{headline, signer_text, step_status};
use vibecheck_core::flow::{stopped, Exit, Stop, EXIT_FAIL, EXIT_PASS};
use vibecheck_core::limits::MAX_RECORD_BYTES;
use vibecheck_core::screen::{screen, Style};
use vibecheck_core::traits::World;

use crate::claims_cmd::{self, ClaimsArgs};

/// At most this many lines in a list on the card; the rest are counted.
const MAX_LINES: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardArgs {
    pub rev: String,
    pub style: Style,
}

pub fn run(w: &World, args: &CardArgs) -> Exit {
    match card(w, &args.rev) {
        Ok((code, text)) => Exit {
            code,
            stdout: screen(args.style, &text),
        },
        Err(stop) => stopped(w, &stop),
    }
}

/// After plain `vibecheck` passed: attack the change's promises with
/// `vibecheck review` (once per code: a review of this tree already on the
/// change's line is reused), then print the card under the run's output.
/// The exit stays the run's: during the trial a broken or weak promise is
/// shown on the card, not turned into a failed run.
pub fn after_check(w: &World, exit: Exit, style: Style) -> Exit {
    // A change that adds or touches no promise gets the run's output as it
    // was: a card would only repeat it.
    if !has_promises(w).unwrap_or(true) {
        return exit;
    }
    let mut out = exit.stdout.clone();
    match break_it(w) {
        Ok(Some(line)) => out.push_str(&line),
        Ok(None) => {}
        Err(stop) => out.push_str(&format!("\nbreak-it could not run: {}\n", stop.message())),
    }
    match card(w, "HEAD") {
        Ok((_, text)) => out.push_str(&format!("\n{}", screen(style, &text))),
        Err(stop) => out.push_str(&format!("\nno card: {}\n", stop.message())),
    }
    Exit {
        code: exit.code,
        stdout: out,
    }
}

/// Whether the latest run of HEAD adds or touches a promise.
fn has_promises(w: &World) -> Result<bool, Stop> {
    let (cx, is_jj) = open(w)?;
    let target = vibecheck_core::flow::lookup::resolve(w, &cx, is_jj, "HEAD")?;
    let f = gather(w, &cx, &target.commit, Reach::Local)?;
    Ok(f.latest()
        .is_some_and(|r| !promise_ids(&r.bundle).is_empty()))
}

/// Runs `vibecheck review` on HEAD against the run's base when the change
/// adds or touches a promise with a test and no review of this code is on
/// its line yet. Says how long it took.
fn break_it(w: &World) -> Result<Option<String>, Stop> {
    let (cx, is_jj) = open(w)?;
    let target = vibecheck_core::flow::lookup::resolve(w, &cx, is_jj, "HEAD")?;
    let f = gather(w, &cx, &target.commit, Reach::Local)?;
    let Some(run) = f.latest() else {
        return Ok(None);
    };
    let b = &run.bundle;
    let Some(c) = &b.claims else {
        return Ok(None);
    };
    let has_test = c.new.iter().any(|n| !n.files.is_empty())
        || c.kept
            .iter()
            .any(|k| k.touched_count > 0 || k.rerun.is_some());
    if !has_test {
        return Ok(None);
    }
    if latest_review(w, &cx.repo, &target.commit)
        .is_some_and(|r| r["subject"]["tree_hash"] == b.subject.tree_hash.as_str())
    {
        return Ok(None);
    }
    let args = vibecheck_reviewer::plan::ReviewArgs {
        base: b.subject.base_commit.clone(),
        head: target.commit.clone(),
        session: None,
        max_mutants: vibecheck_reviewer::limits::DEFAULT_MAX_MUTANTS,
        reading: None,
        guide: None,
        packet: false,
        out: None,
        keep_worktree: false,
    };
    let started = w.clock.monotonic_ms();
    let r = vibecheck_reviewer::review::run(w, &args);
    let took = secs(w.clock.monotonic_ms().saturating_sub(started));
    Ok(Some(if r.code > EXIT_FAIL {
        format!("\nbreak-it could not finish ({took}); see the lines above\n")
    } else {
        format!("\nbreak-it: attacked this change's promises in {took}\n")
    }))
}

/// The card's text, and 0 only when the run passed and no promise of the
/// change is broken.
pub fn card(w: &World, rev: &str) -> Result<(i32, String), Stop> {
    let (cx, is_jj) = open(w)?;
    let target = vibecheck_core::flow::lookup::resolve(w, &cx, is_jj, rev)?;
    let f = gather(w, &cx, &target.commit, Reach::Local)?;
    let Some(run) = f.latest() else {
        return Err(Stop::Usage(format!(
            "no checked run of {rev}; run vibecheck on it first"
        )));
    };
    let b = &run.bundle;
    let report = claims_json(w, &target.commit, &b.subject.base_commit)?;
    let code_commit = f.same_code.last().unwrap_or(&target.commit).clone();
    let info = w
        .git
        .commit_info(&cx.repo, &code_commit)
        .map_err(|e| Stop::Internal(e.to_string()))?;
    let review = latest_review(w, &cx.repo, &target.commit);
    let read = |path: &str| record_at(w, &cx.repo, &target.commit, path);
    let promises = promise_ids(b);
    let claims: Vec<&Value> = report
        .as_ref()
        .and_then(|r| r["claims"].as_array())
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    let mut look = Vec::new();
    let mut out = format!(
        "vibecheck card: {} \"{}\"\n",
        short(&code_commit).get(..7).unwrap_or(&code_commit),
        info.subject
    );
    let body = promises_text(b, &claims, &read, &mut look);
    let earlier = earlier_text(&claims, &promises);
    for f in b.claims.iter().flat_map(|c| c.flags()) {
        look.push(format!("{f}; a person should look at this"));
    }
    if let Some(r) = &review {
        look.extend(review_notes(r));
    }
    let broken_ids: Vec<&str> = promises
        .iter()
        .filter(|id| state_of(&claims, id) == Some("broken"))
        .map(String::as_str)
        .collect();
    out.push_str(&head_lines(b, run.signer, &broken_ids, look.len()));
    out.push_str(&body);
    out.push_str(&earlier);
    out.push_str(&checks_text(b));
    out.push_str(&time_text(b));
    if !look.is_empty() {
        out.push_str("\nFor you to look at:\n");
        out.push_str(&listed(&look));
    }
    out.push_str("\nNot shown by anything here:\n");
    out.push_str(&listed(&not_shown(b, &claims, &promises)));
    if report.is_none() {
        out.push_str(
            "  - every promise's state now: the claims could not be read at this commit\n",
        );
    }
    let code = if b.result == vibecheck_core::bundle::Verdict::Pass && broken_ids.is_empty() {
        EXIT_PASS
    } else {
        EXIT_FAIL
    };
    Ok((code, out))
}

/// The card's headline and the change's size and signer.
fn head_lines(
    b: &Attestation,
    signer: vibecheck_core::keys::Signer,
    broken_ids: &[&str],
    looks: usize,
) -> String {
    let but = match broken_ids {
        [] => String::new(),
        [one] => format!("; but its promise is BROKEN: {one}"),
        many => format!(
            "; but {} promises are BROKEN: {}",
            many.len(),
            many.join(", ")
        ),
    };
    let look = match looks {
        0 => String::new(),
        1 => " · 1 thing for you to look at".to_string(),
        n => format!(" · {n} things for you to look at"),
    };
    format!(
        "  {}{but}{look}\n  compared with {} · {} files, +{} -{} · {}\n\n",
        headline(b),
        short(&b.subject.base_commit).get(..7).unwrap_or_default(),
        b.change.files_changed,
        b.change.insertions,
        b.change.deletions,
        signer_text(signer)
    )
}

/// The claims report at this commit against the run's base, as `vibecheck
/// claims --json` gives it, with this machine's trust. `None` when there is
/// no claims file or it cannot be read.
fn claims_json(w: &World, commit: &str, base: &str) -> Result<Option<Value>, Stop> {
    let args = ClaimsArgs {
        gate: false,
        rev: commit.to_string(),
        base: Some(base.to_string()),
        require: None,
        ledger_key_files: Vec::new(),
        json: true,
        claims_file: vibecheck_core::claims::CLAIMS_FILE.to_string(),
    };
    let exit = claims_cmd::run(w, &args);
    if exit.code != EXIT_PASS {
        return Ok(None);
    }
    Ok(serde_json::from_str(&exit.stdout).ok())
}

/// The claims this change adds, or whose code or test it touched.
fn promise_ids(b: &Attestation) -> Vec<String> {
    let Some(c) = &b.claims else {
        return Vec::new();
    };
    c.new
        .iter()
        .map(|n| n.id.clone())
        .chain(
            c.kept
                .iter()
                .filter(|k| k.touched_count > 0 || k.rerun.is_some())
                .map(|k| k.id.clone()),
        )
        .collect()
}

fn find<'a>(claims: &[&'a Value], id: &str) -> Option<&'a Value> {
    claims.iter().copied().find(|c| c["id"] == id)
}

fn state_of<'a>(claims: &[&'a Value], id: &str) -> Option<&'a str> {
    find(claims, id).and_then(|c| c["state"].as_str())
}

fn state_words(state: &str) -> String {
    match state {
        "holds" => "holds".into(),
        "broken" => "BROKEN".into(),
        "old_cases_only" => "holds for old cases only".into(),
        other => other.replace('_', " "),
    }
}

/// A committed record at the commit, read whole.
fn record_at(w: &World, repo: &Path, commit: &str, path: &str) -> Option<Value> {
    let bytes = w
        .git
        .read_file_at(repo, commit, path, MAX_RECORD_BYTES)
        .ok()??;
    serde_json::from_slice(&bytes).ok()
}

/// The newest record of `kind` the claims report checked and found current
/// for this claim (made for this wording and these files).
fn current<'a>(claim: &'a Value, kind: &str) -> Vec<&'a Value> {
    claim["evidence"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|e| e["kind"] == kind && e["why_not"].is_null())
                .collect()
        })
        .unwrap_or_default()
}

fn newest(records: Vec<Value>) -> Option<Value> {
    records
        .into_iter()
        .max_by(|a, b| a["produced_at"].as_str().cmp(&b["produced_at"].as_str()))
}

fn promises_text(
    b: &Attestation,
    claims: &[&Value],
    read: &dyn Fn(&str) -> Option<Value>,
    look: &mut Vec<String>,
) -> String {
    let Some(c) = &b.claims else {
        return "This change promises nothing: the repo has no claims.toml\n".into();
    };
    let mut out = String::new();
    if c.new.is_empty()
        && !c
            .kept
            .iter()
            .any(|k| k.touched_count > 0 || k.rerun.is_some())
    {
        out.push_str(&match &c.reason {
            Some(r) => format!("This change promises nothing new. Its reason: {r}\n"),
            None => "This change promises nothing new, and gives no reason\n".into(),
        });
    } else {
        out.push_str("This change promises\n");
    }
    for n in &c.new {
        out.push_str(&format!("  {}: {}\n", n.id, n.says));
        let shown = failed_before(c, n) && succeeded(&n.after);
        out.push_str(&format!(
            "    shown        {}\n",
            if shown {
                format!(
                    "failed on the old code, as it should ({}); passes now",
                    n.matched_line.as_deref().unwrap_or_default().trim()
                )
            } else {
                format!(
                    "NOT SHOWN: old code {}, new code {}",
                    step_status(&n.before),
                    step_status(&n.after)
                )
            }
        ));
        out.push_str(&attacks(&n.id, claims, read, look));
    }
    for k in c
        .kept
        .iter()
        .filter(|k| k.touched_count > 0 || k.rerun.is_some())
    {
        out.push_str(&format!(
            "  {} (kept, its code touched): {}\n",
            k.id, k.says
        ));
        let shown = k.shown_again(c);
        out.push_str(&format!(
            "    shown        {}\n",
            if shown {
                "its edited test failed on the old code and passes now".to_string()
            } else if holds(k) {
                format!(
                    "its test passes, which covers only the cases it already had ({} touched)",
                    k.touched.join(", ")
                )
            } else {
                format!("its test fails now ({})", step_status(&k.after))
            }
        ));
        out.push_str(&attacks(&k.id, claims, read, look));
    }
    out
}

/// Break-it, the second reader, old versus new, and the state now, for one
/// promise.
fn attacks(
    id: &str,
    claims: &[&Value],
    read: &dyn Fn(&str) -> Option<Value>,
    look: &mut Vec<String>,
) -> String {
    let Some(claim) = find(claims, id) else {
        return "    now          not in the claims report at this commit\n".into();
    };
    let paths = |kind| -> Vec<Value> {
        current(claim, kind)
            .iter()
            .filter_map(|e| e["path"].as_str().and_then(read))
            .collect()
    };
    let mut out = match newest(paths("review")) {
        Some(r) => review_lines(id, &r, look),
        None => "    break-it     not run on this code (vibecheck review runs it)\n    \
                 reader       no second reader yet\n"
            .to_string(),
    };
    out.push_str(&match newest(paths("comparison")) {
        Some(r) => comparison_line(id, &r, look),
        None => "    old vs new   not run on this code\n".to_string(),
    });
    out.push_str(&now_line(claim));
    out
}

/// What a committed review record says: breaks caught, each one that
/// slipped past, and the second reader's notes.
fn review_lines(id: &str, r: &Value, look: &mut Vec<String>) -> String {
    let mut out = String::new();
    let mutants = r["body"]["mutants"].as_array().cloned().unwrap_or_default();
    let count = |v: &str| mutants.iter().filter(|m| m["result"] == v).count();
    let (killed, survived) = (count("killed"), count("survived"));
    let other = mutants.len() - killed - survived;
    let mut line = if mutants.is_empty() {
        "no break fell in the lines this change added".to_string()
    } else {
        format!("the test caught {killed} of {} breaks", killed + survived)
    };
    if other > 0 {
        line.push_str(&format!(" ({other} more could not be judged)"));
    }
    out.push_str(&format!("    break-it     {line}\n"));
    let missed = missed_by_line(&mutants);
    for (place, kinds) in &missed {
        out.push_str(&format!(
            "                 slipped past: {place}: {} ({})\n",
            plural(kinds.len(), "break"),
            kinds.join(", ")
        ));
    }
    if survived > 0 {
        look.push(format!(
            "{id}: its test missed {} in {} (listed above)",
            plural(survived, "break"),
            plural(missed.len(), "line")
        ));
    }
    let notes: Vec<&str> = r["body"]["reviewer_notes"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if notes.is_empty() {
        out.push_str(
            "    reader       no second reader yet (vibecheck review --packet gives one what it needs)\n",
        );
    }
    for n in notes {
        out.push_str(&format!(
            "    reader       {n} (its opinion; it never raises strength)\n"
        ));
        if n.contains("does not check") {
            look.push(format!("{id}: {n}"));
        }
    }
    out
}

fn plural(n: usize, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// The breaks that slipped past, one entry per line of code they broke:
/// where and what the line was, then what kind of break each was. A
/// description not in the reviewer's usual shape is its own entry, whole.
fn missed_by_line(mutants: &[Value]) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for m in mutants.iter().filter(|m| m["result"] == "survived") {
        let d = m["description"].as_str().unwrap_or_default();
        let (place, kind) = match (d.split_once(": took `"), d.rsplit_once(" (")) {
            (Some((loc, rest)), Some((_, kind))) => match rest.split_once("` and changed it") {
                Some((code, _)) => (
                    format!("{loc}, `{code}`"),
                    kind.trim_end_matches(')').to_string(),
                ),
                None => (d.to_string(), String::new()),
            },
            _ => (d.to_string(), String::new()),
        };
        match out.iter_mut().find(|(p, _)| *p == place) {
            Some((_, kinds)) => kinds.push(kind),
            None => out.push((place, vec![kind])),
        }
    }
    out
}

/// What a committed comparison record says about old versus new.
fn comparison_line(id: &str, r: &Value, look: &mut Vec<String>) -> String {
    let inputs = r["body"]["inputs"].as_u64().unwrap_or(0);
    let diffs = r["body"]["differences"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let undeclared: Vec<&Value> = diffs.iter().filter(|d| d["declared"] == false).collect();
    let mut cats: Vec<&str> = undeclared
        .iter()
        .filter_map(|d| d["category"].as_str())
        .collect();
    cats.sort_unstable();
    cats.dedup();
    if !undeclared.is_empty() {
        look.push(format!(
            "{id}: old and new differ where nothing was promised: {}",
            cats.join(", ")
        ));
    }
    format!(
        "    old vs new   {inputs} inputs compared fully: {} differ as promised, {} differ in ways nobody promised\n",
        diffs.len() - undeclared.len(),
        undeclared.len()
    )
}

/// The promise's state now, with every strength its counted records give.
fn now_line(claim: &Value) -> String {
    let state = claim["state"].as_str().unwrap_or("unknown");
    let strengths: Vec<String> = claim["strengths"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|s| {
                    format!(
                        "{} ({})",
                        s["label"].as_str().unwrap_or_default().replace('_', " "),
                        s["trust"].as_str().unwrap_or_default()
                    )
                })
                .collect()
        })
        .unwrap_or_default();
    format!(
        "    now          {}{}\n",
        state_words(state),
        if strengths.is_empty() {
            String::new()
        } else {
            format!(": {}", strengths.join(", "))
        }
    )
}

/// Every other claim, counted by state; the ones that do not hold named.
fn earlier_text(claims: &[&Value], promises: &[String]) -> String {
    let others: Vec<&&Value> = claims
        .iter()
        .filter(|c| !promises.iter().any(|p| c["id"] == p.as_str()))
        .collect();
    if others.is_empty() {
        return String::new();
    }
    let mut states: Vec<&str> = others.iter().filter_map(|c| c["state"].as_str()).collect();
    states.sort_unstable();
    let mut counts: Vec<String> = Vec::new();
    for s in {
        let mut d = states.clone();
        d.dedup();
        d
    } {
        counts.push(format!(
            "{} {}",
            states.iter().filter(|x| **x == s).count(),
            state_words(s)
        ));
    }
    let mut out = format!(
        "\nEarlier promises ({}): {}\n",
        others.len(),
        counts.join(" · ")
    );
    let not_holding: Vec<String> = others
        .iter()
        .filter(|c| c["state"] != "holds")
        .map(|c| {
            let live = c["required_strength"] == "observed";
            format!(
                "{} {}{}",
                state_words(c["state"].as_str().unwrap_or("unknown")),
                c["id"].as_str().unwrap_or_default(),
                if live {
                    " (only the running app can show it)"
                } else {
                    ""
                }
            )
        })
        .collect();
    out.push_str(&listed(&not_holding));
    out
}

fn checks_text(b: &Attestation) -> String {
    let req: Vec<_> = b.checks.iter().filter(|s| s.required).collect();
    let ok = req.iter().filter(|s| succeeded(s)).count();
    format!(
        "\nChecks: {ok} of {} required passed on a clean copy{}\n",
        req.len(),
        if b.skipped.is_empty() {
            String::new()
        } else {
            format!(", {} skipped", b.skipped.len())
        }
    )
}

fn secs(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 60 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{}.{}s", s, (ms % 1000) / 100)
    }
}

/// Where the run's time went, from the durations the run recorded.
fn time_text(b: &Attestation) -> String {
    let sum = |steps: &[vibecheck_core::bundle::StepRecord]| -> u64 {
        steps.iter().map(|s| s.duration_ms).sum()
    };
    let mut parts = vec![
        format!("setup {}", secs(sum(&b.setup))),
        format!("checks {}", secs(sum(&b.checks))),
    ];
    if let Some(c) = &b.claims {
        let tests: u64 = c
            .new
            .iter()
            .map(|n| n.after.duration_ms)
            .chain(c.kept.iter().map(|k| k.after.duration_ms))
            .sum();
        if !c.new.is_empty() || !c.kept.is_empty() {
            parts.push(format!("promise tests {}", secs(tests)));
        }
        let before: u64 = c.new.iter().map(|n| n.before.duration_ms).sum::<u64>()
            + c.kept
                .iter()
                .filter_map(|k| k.rerun.as_ref())
                .map(|r| r.before.duration_ms)
                .sum::<u64>();
        if !c.base_setup.is_empty() || before > 0 {
            parts.push(format!(
                "old code {} (its setup {})",
                secs(before),
                secs(sum(&c.base_setup))
            ));
        }
    }
    format!(
        "Time: {} (steps as recorded; checks may run in parallel)\n",
        parts.join(" · ")
    )
}

/// The newest review report on the change's line of commits: the open notes
/// a review left that no promise covers, never counted.
fn latest_review(w: &World, repo: &Path, commit: &str) -> Option<Value> {
    let line = vibecheck_core::flow::change_of(w, repo, commit).ok()?;
    line.iter().find_map(|c| {
        record_at(
            w,
            repo,
            commit,
            &format!(".vibecheck/review/{}/report.json", c.id),
        )
    })
}

fn review_notes(r: &Value) -> Vec<String> {
    let open: Vec<&Value> = r["findings"]
        .as_array()
        .map(|a| a.iter().filter(|f| f["status"] == "open").collect())
        .unwrap_or_default();
    let untested: Vec<&str> = open
        .iter()
        .filter(|f| f["kind"] == "uncovered-change")
        .filter_map(|f| f["path"].as_str())
        .collect();
    let mut notes = Vec::new();
    if !untested.is_empty() {
        notes.push(format!(
            "new code no promise's test covers, in {} (a review note, not counted)",
            untested.join(", ")
        ));
    }
    notes
}

fn not_shown(b: &Attestation, claims: &[&Value], promises: &[String]) -> Vec<String> {
    let mut lines: Vec<String> = vibecheck_core::flow::show::not_proven(b)
        .lines()
        .skip(1)
        .map(|l| l.trim_start_matches("  - ").to_string())
        .collect();
    for id in promises {
        if let Some(c) = find(claims, id) {
            for l in c["not_proven"].as_array().into_iter().flatten() {
                // The run's own lines already say these in its words.
                let said = |s: &str| {
                    s.contains("forged")
                        || s.contains("hermetic")
                        || (s.contains("depends_on lists everything")
                            && lines
                                .iter()
                                .any(|l| l.contains("depends_on lists everything")))
                };
                if let Some(s) = l.as_str().filter(|s| !said(s)) {
                    let s = s.to_string();
                    if !lines.contains(&s) {
                        lines.push(s);
                    }
                }
            }
        }
    }
    lines
}

fn listed(lines: &[String]) -> String {
    let mut out = String::new();
    for l in lines.iter().take(MAX_LINES * 3) {
        out.push_str(&format!("  - {l}\n"));
    }
    if lines.len() > MAX_LINES * 3 {
        out.push_str(&format!("  - and {} more\n", lines.len() - MAX_LINES * 3));
    }
    out
}
