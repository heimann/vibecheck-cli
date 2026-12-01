//! The plain report of what vibecheck covers and what it doesn't, and the
//! same facts as JSON (`vibecheck/adopt/v0`).

use serde_json::{json, Value};

use crate::compare::{Comparison, JobReport, Outcome, Verdict};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Github {
    /// Not asked for.
    Off,
    Unavailable(String),
    Read {
        repo: String,
        /// Push and merge-queue runs read.
        runs: usize,
        /// Runs whose code vibecheck also ran.
        compared: usize,
        replayed: usize,
        /// Runs on code vibecheck has no run of.
        no_vibecheck_run: usize,
        /// Why replays asked for could not run, such as git failing to
        /// fetch CI's commit, each in its own words.
        replay_problems: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Adoption {
    pub workflows: Vec<String>,
    /// Workflows that could not be read, and why.
    pub unread: Vec<(String, String)>,
    pub jobs: Vec<JobReport>,
    /// What vibecheck takes on trust from this machine, one line each.
    pub assumptions: Vec<String>,
    /// Steps left out because they decide nothing, counted by reason.
    pub left_out: Vec<String>,
    pub files: Vec<String>,
    pub github: Github,
    pub notes: Vec<String>,
    pub next: Vec<String>,
}

pub fn label(v: &Verdict) -> (&'static str, &'static str) {
    match v {
        Verdict::Safe => ("[+]", "SAFE TO SWITCH OFF"),
        Verdict::NotYet => ("[~]", "NOT YET"),
        Verdict::Disagrees => ("[X]", "DISAGREES"),
        Verdict::NotMirrored(_) => ("[ ]", "NOT MIRRORED"),
        Verdict::Keep(_) => ("[-]", "KEEP IN CI"),
    }
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

fn evidence_line(j: &JobReport) -> String {
    // Nothing compared yet, as on a first adopt: say what to do, not a count of zero.
    if j.agree == 0 && j.skipped == 0 && j.disagree.is_empty() {
        return format!(
            "keep it in CI for now: switching it off needs {} runs where CI and vibecheck agree, one of them a failure",
            j.need
        );
    }
    let fails = match j.agree_fail {
        0 => "none of them a failure both caught".to_string(),
        1 => "1 of them a failure both caught".to_string(),
        n => format!("{n} of them failures both caught"),
    };
    let runs = if j.agree == 1 {
        "run agrees"
    } else {
        "runs agree"
    };
    format!("{} {runs} ({fails}); {} needed", j.agree, j.need)
}

fn job_lines(j: &JobReport, out: &mut String) {
    let (glyph, word) = label(&j.verdict);
    let wf = j.workflow.rsplit('/').next().unwrap_or(&j.workflow);
    out.push_str(&format!("  {glyph} {word:<19} {wf} / {}\n", j.job));
    match &j.verdict {
        Verdict::Keep(why) => out.push_str(&format!("      {why}\n")),
        Verdict::NotMirrored(gaps) => {
            for g in gaps {
                out.push_str(&format!("      - {g}\n"));
            }
        }
        Verdict::Disagrees => {
            for c in j.disagree.iter().take(3) {
                out.push_str(&format!("      at {}: {}\n", short(&c.commit), c.detail));
                out.push_str(&format!(
                    "        CI: {}\n        vibecheck: {}\n",
                    c.ci_url, c.vc_source
                ));
            }
            out.push_str(&format!("      {}\n", evidence_line(j)));
        }
        Verdict::Safe | Verdict::NotYet => {
            out.push_str(&format!("      {}\n", evidence_line(j)));
            if let Some(c) = &j.latest {
                out.push_str(&format!(
                    "      latest at {}: both {}; CI {}, vibecheck {}\n",
                    short(&c.commit),
                    if c.ci == Outcome::Pass {
                        "passed"
                    } else {
                        "failed"
                    },
                    c.ci_url,
                    c.vc_source
                ));
            }
            if let Some(why) = j.skipped_why.as_ref().filter(|_| j.skipped > 0) {
                // Runs that could not be compared never count; say so, so
                // a replay that did not count is not a mystery.
                out.push_str(&format!(
                    "      {} not compared: {why}\n",
                    if j.skipped == 1 {
                        "1 run".to_string()
                    } else {
                        format!("{} runs, most often", j.skipped)
                    }
                ));
            }
        }
    }
    if !matches!(j.verdict, Verdict::Keep(_)) {
        // Services and containers are listed once, under what this machine provides.
        for n in j
            .notes
            .iter()
            .filter(|n| !n.contains("services") && !n.contains("container"))
        {
            out.push_str(&format!("      note: {n}\n"));
        }
    }
    if !matches!(j.verdict, Verdict::Keep(_) | Verdict::NotMirrored(_)) {
        run_lines(j, out);
    }
}

fn passed(ok: bool) -> &'static str {
    if ok {
        "passed"
    } else {
        "failed"
    }
}

/// Every run of the job, one line each, so a count can be checked run by
/// run: the commit, each side's result, and whether it counted.
fn run_lines(j: &JobReport, out: &mut String) {
    let mut lines: Vec<(&str, String)> = j
        .compared
        .iter()
        .map(|c| {
            let counted = if c.agrees() { "agrees" } else { "DISAGREES" };
            (
                c.commit.as_str(),
                format!(
                    "CI {}, vibecheck {}: {counted}",
                    passed(c.ci == Outcome::Pass),
                    passed(c.vc == Outcome::Pass)
                ),
            )
        })
        .collect();
    lines.extend(j.not_compared.iter().map(|s| {
        let ci = match s.ci.as_str() {
            "success" => "passed",
            "failure" => "failed",
            other => other,
        };
        (
            s.commit.as_str(),
            format!(
                "CI {ci}, vibecheck's run {}: not compared, {}",
                if s.vc_passed {
                    "passed"
                } else {
                    "failed a step"
                },
                s.why
            ),
        )
    }));
    if lines.is_empty() {
        return;
    }
    out.push_str("      run by run:\n");
    for (commit, line) in lines {
        out.push_str(&format!("        {} {line}\n", short(commit)));
    }
}

pub fn not_proven() -> Vec<&'static str> {
    vec![
        "that this machine has what CI's machine had: runs that agree show it did for those commits, not that it always will",
        "that vibecheck catches every failure CI would: a job is safe only once both caught a failure, and one is not all",
        "that a check found by its command in a hand-written vibecheck.toml runs with CI's variables and services",
        "that the key that signed vibecheck's runs was not used to forge them, as for every vibecheck run",
    ]
}

fn jobs(a: &Adoption, out: &mut String) {
    for j in &a.jobs {
        job_lines(j, out);
    }
    for (path, why) in &a.unread {
        out.push_str(&format!("  [?] CAN'T READ          {path}: {why}\n"));
    }
    if !a.assumptions.is_empty() {
        out.push_str("\nCI sets these up itself; vibecheck uses this machine's\n");
        for l in &a.assumptions {
            out.push_str(&format!("  - {l}\n"));
        }
    }
    if !a.left_out.is_empty() {
        out.push_str(&format!(
            "Left out, since they can't fail a change: {}\n",
            a.left_out.join(", ")
        ));
    }
}

fn side_by_side(a: &Adoption, out: &mut String) {
    out.push_str("\nCI's results\n");
    match &a.github {
        Github::Off => out.push_str("  not read (--no-github)\n"),
        Github::Unavailable(why) => out.push_str(&format!("  {why}\n")),
        Github::Read {
            repo,
            runs,
            compared,
            replayed,
            no_vibecheck_run,
            replay_problems,
        } => {
            out.push_str(&format!(
                "  {runs} finished CI runs read from {repo}; {compared} on code vibecheck also ran{}\n",
                if *replayed > 0 { format!(" ({replayed} replayed here)") } else { String::new() }
            ));
            if *no_vibecheck_run > 0 {
                out.push_str(&format!(
                    "  {no_vibecheck_run} on code vibecheck has no run of\n"
                ));
            }
            if repo.contains("github.com/") {
                out.push_str("  GitHub's pull request runs are left out: they test a merge with the base, but name the pull request's commit\n");
            }
            if !replay_problems.is_empty() {
                out.push_str("\nReplays that could not run\n");
                for p in replay_problems {
                    out.push_str(&format!("  {p}\n"));
                }
            }
        }
    }
}

pub fn text(a: &Adoption) -> String {
    let merge: Vec<&JobReport> = a
        .jobs
        .iter()
        .filter(|j| !matches!(j.verdict, Verdict::Keep(_)))
        .collect();
    let safe = merge.iter().filter(|j| j.verdict == Verdict::Safe).count();
    let mirrored = merge
        .iter()
        .filter(|j| !matches!(j.verdict, Verdict::NotMirrored(_)))
        .count();
    let mut out = format!(
        "vibecheck adopt: {} CI job{} that check{} merges; {mirrored} mirrored by vibecheck, {safe} safe to switch off\n",
        merge.len(),
        if merge.len() == 1 { "" } else { "s" },
        if merge.len() == 1 { "s" } else { "" }
    );
    let no_ci = a.workflows.is_empty() && a.unread.is_empty();
    if no_ci {
        out.push_str("read: no CI files (.github/workflows/, .gitlab-ci.yml or .circleci/config.yml), so there is nothing to copy or compare\n");
    } else {
        out.push_str(&format!(
            "read: {}\n\nCI jobs\n",
            if a.workflows.is_empty() {
                "nothing it could read (see below)".to_string()
            } else {
                a.workflows.join(", ")
            }
        ));
        jobs(a, &mut out);
        side_by_side(a, &mut out);
    }
    for n in &a.notes {
        out.push_str(&format!("  {n}\n"));
    }
    out.push_str("\nFiles\n");
    for f in &a.files {
        out.push_str(&format!("  {f}\n"));
    }
    out.push_str("\nNext\n");
    for (i, n) in a.next.iter().enumerate() {
        out.push_str(&format!("  {}. {n}\n", i + 1));
    }
    out
}

fn comparison_json(c: &Comparison) -> Value {
    let o = |x: Outcome| if x == Outcome::Pass { "pass" } else { "fail" };
    json!({"commit": c.commit, "ci": o(c.ci), "vibecheck": o(c.vc), "agrees": c.agrees(), "same_failure": c.same_failure,
           "ci_url": c.ci_url, "vibecheck_run": c.vc_source, "replayed": c.replay, "detail": c.detail, "compared": true})
}

pub fn json(a: &Adoption) -> Value {
    let jobs: Vec<Value> = a
        .jobs
        .iter()
        .map(|j| {
            let (_, word) = label(&j.verdict);
            let reasons: Vec<String> = match &j.verdict {
                Verdict::NotMirrored(g) => g.clone(),
                Verdict::Keep(w) => vec![w.clone()],
                _ => Vec::new(),
            };
            json!({"workflow": j.workflow, "job": j.job, "verdict": word.to_lowercase().replace(' ', "_"),
                   "reasons": reasons, "agree": j.agree, "agree_fail": j.agree_fail, "need": j.need,
                   "disagree": j.disagree.iter().map(comparison_json).collect::<Vec<_>>(),
                   "latest": j.latest.as_ref().map(comparison_json), "not_compared": j.skipped,
                   "not_compared_why": j.skipped_why, "notes": j.notes,
                   "runs": j.compared.iter().map(comparison_json)
                       .chain(j.not_compared.iter().map(|s| json!({"commit": s.commit, "ci": s.ci,
                           "vibecheck": if s.vc_passed { "pass" } else { "fail" },
                           "compared": false, "why": s.why})))
                       .collect::<Vec<_>>()})
        })
        .collect();
    let github = match &a.github {
        Github::Off => json!({"read": false}),
        Github::Unavailable(why) => json!({"read": false, "why": why}),
        Github::Read {
            repo,
            runs,
            compared,
            replayed,
            no_vibecheck_run,
            replay_problems,
        } => json!({
            "read": true, "repo": repo, "runs": runs, "compared": compared, "replayed": replayed,
            "no_vibecheck_run": no_vibecheck_run, "replay_problems": replay_problems}),
    };
    json!({"schema": "vibecheck/adopt/v0", "workflows": a.workflows,
           "unread": a.unread.iter().map(|(p, w)| json!({"path": p, "why": w})).collect::<Vec<_>>(),
           "jobs": jobs, "assumptions": a.assumptions, "left_out": a.left_out, "files": a.files,
           "github": github, "notes": a.notes, "next": a.next, "not_proven": not_proven()})
}
