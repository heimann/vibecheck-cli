//! Turns what the review run saw into findings, each with how it stands.

use std::collections::BTreeMap;

use crate::classify::RunVerdict;
use crate::plan::Plan;
use crate::probe::{Probed, Target};
use crate::report::{finding, finding_id, Finding, Kind};

/// The id of the weak-test finding a surviving break raises. A later review
/// that tries the same break computes the same id, so it can mark it fixed.
pub fn weak_id(claim: &str, m: &crate::mutate::Mutant) -> String {
    finding_id(Kind::WeakTest, &[claim, &m.file, &m.before, &m.after])
}

pub fn collect(plan: &Plan, probed: &Probed) -> Vec<Finding> {
    let mut out = Vec::new();
    for t in &probed.targets {
        claim_findings(t, &mut out);
    }
    for path in &probed.uncovered {
        let mut f = finding(
            Kind::UncoveredChange,
            &[path],
            format!(
                "This change adds code in {path}, and no claim the change adds or rewords \
                 has a working test that depends on it, so nothing shows what that code now does."
            ),
        );
        f.path = Some(path.clone());
        out.push(f);
    }
    unprobed(probed, &mut out);
    removed(plan, probed, &mut out);
    unique_ids(&mut out);
    for r in plan.readings.iter().filter(|r| !r.matches) {
        let mut f = finding(
            Kind::ReadingMismatch,
            &[&r.claim, &r.why],
            format!(
                "A second reader judged that the test for {} does not check its sentence: {}",
                r.claim,
                r.why.trim()
            ),
        );
        f.claim = Some(r.claim.clone());
        out.push(f);
    }
    if plan.same_session() && !probed.targets.is_empty() {
        out.push(finding(
            Kind::SelfReview,
            &[plan.author_session.as_deref().unwrap_or("-"), plan.reviewer_session.as_deref().unwrap_or("-")],
            match (&plan.author_session, &plan.reviewer_session) {
                (Some(_), Some(_)) => "The reviewer ran in the same session as the author, so this is not an independent review.".into(),
                (None, _) => "No attestation for this commit says which session wrote it, so the review cannot show it is independent.".into(),
                (_, None) => "The reviewer gave no session id (--session or VIBECHECK_SESSION), so the review cannot show it is independent.".into(),
            },
        ));
    }
    out
}

fn claim_findings(t: &Target, out: &mut Vec<Finding>) {
    let id = &t.claim.id;
    let Some(test) = &t.claim.test else {
        let mut f = finding(
            Kind::NoTest,
            &[id],
            format!("Claim {id} has no test, so the reviewer had nothing to break it against."),
        );
        f.claim = Some(id.clone());
        out.push(f);
        return;
    };
    if !t.clean_usable {
        let mut f = finding(
            Kind::BaselineFailed,
            &[id, &t.claim_sha256],
            format!("The test for {id} (`{}`) did not pass cleanly as committed, so no break could be judged.", test.run),
        );
        f.claim = Some(id.clone());
        f.evidence = vec![format!("evidence/{id}/logs/clean.log")];
        out.push(f);
        return;
    }
    for (m, r) in t
        .results
        .iter()
        .filter(|(_, r)| r.result == RunVerdict::Survived)
    {
        let mut f = finding(
            Kind::WeakTest,
            &[id, &m.file, &m.before, &m.after],
            format!(
                "The test for \"{}\" still passed after the reviewer {}.",
                t.claim.says,
                crate::probe::describe(m)
            ),
        );
        f.id = weak_id(id, m);
        f.claim = Some(id.clone());
        f.path = Some(m.file.clone());
        f.evidence = vec![format!("evidence/{id}/{}", r.log_path)];
        out.push(f);
    }
    edited_findings(t, out);
    unjudged(t, out);
}

/// One finding naming every break whose run could not be judged, and why.
fn unjudged(t: &Target, out: &mut Vec<Finding>) {
    let id = &t.claim.id;
    let unjudged: Vec<_> = t
        .results
        .iter()
        .filter(|(_, r)| matches!(r.result, RunVerdict::Unclear | RunVerdict::DidNotBuild))
        .collect();
    if !unjudged.is_empty() {
        let each: Vec<String> = unjudged
            .iter()
            .map(|(m, r)| {
                format!(
                    "{}:{} ({}): {}",
                    m.file,
                    m.line,
                    m.operator,
                    why_unjudged(r)
                )
            })
            .collect();
        let mut f = finding(
            Kind::Unjudged,
            &[id, &t.deps_sha256],
            format!(
                "{} of the breaks tried against {id} could not be judged: {}.",
                unjudged.len(),
                each.join("; ")
            ),
        );
        f.claim = Some(id.clone());
        f.evidence = unjudged
            .iter()
            .map(|(_, r)| format!("evidence/{id}/{}", r.log_path))
            .collect();
        out.push(f);
    }
}

/// Why one break's run could not be judged, from how the run ended.
fn why_unjudged(r: &crate::record::MutantResult) -> String {
    if r.result == RunVerdict::DidNotBuild {
        return "the code did not build with the break in place".into();
    }
    match &r.ended {
        Some(e) if e.timed_out => "the test timed out".into(),
        Some(e) if e.changed_tracked => {
            "the test changed tracked files other than the broken one".into()
        }
        Some(e) => match e.exit_code {
            None => "the test was stopped without an exit code".into(),
            Some(n) => format!("the test was stopped by a signal (exit {n})"),
        },
        None => "the record does not say how the run ended".into(),
    }
}

/// A kept claim whose test this change edited: said, and when the test as it
/// was at the base does not pass on the change, a blocking finding.
fn edited_findings(t: &Target, out: &mut Vec<Finding>) {
    let id = &t.claim.id;
    let Some(base) = &t.base_run else {
        return;
    };
    let passed = crate::classify::clean_run_usable(crate::classify::Ended {
        exit_code: base.outcome.exit_code,
        timed_out: base.outcome.timed_out,
        log: &base.log,
    });
    let files = t.edited.join(", ");
    let mut f = finding(
        Kind::EditedTest,
        &[id, &files],
        format!(
            "This change edited the test of {id} ({files}) but kept its sentence, so the reviewer gives it no \"reviewed\" from the edited test. The test as it was at the base {} on this change.",
            if passed { "passes" } else { "does not pass" }
        ),
    );
    f.claim = Some(id.clone());
    f.evidence = vec![format!("evidence/{id}/logs/base-test.log")];
    out.push(f);
    if passed {
        return;
    }
    let how = if base.outcome.timed_out {
        "it timed out".to_string()
    } else {
        format!(
            "exit {}",
            base.outcome
                .exit_code
                .map_or("none".into(), |c| c.to_string())
        )
    };
    let mut f = finding(
        Kind::BaseTestFails,
        &[id, &files, &t.deps_sha256],
        format!(
            "The test of {id} as it was at the base does not pass on this change ({how}): the change may break \"{}\" while its edit to the test hides that.",
            t.claim.says
        ),
    );
    f.claim = Some(id.clone());
    f.evidence = vec![format!("evidence/{id}/logs/base-test.log")];
    out.push(f);
}

/// Changed code files a probed claim depends on, with lines this change
/// removed. A break only ever changes an added line, and putting a removed
/// line back restores the old code, which a test passes on, so that shows
/// nothing; only a test that was there before can judge a removal.
fn removed(plan: &Plan, probed: &Probed, out: &mut Vec<Finding>) {
    let covered = |path: &str| {
        probed
            .targets
            .iter()
            .any(|t| t.probed() && crate::claims::covers(&t.claim, path))
    };
    for f in &plan.files {
        let code =
            crate::mutate::lang_of(&f.path).is_some() && !crate::mutate::is_test_path(&f.path);
        if f.removed == 0 || f.unreadable.is_some() || !code || !covered(&f.path) {
            continue;
        }
        let mut found = finding(
            Kind::UnprobedChange,
            &[&f.path, "removed"],
            format!(
                "This change removed {} from {}, which a claim depends on. Breaks go only into added lines, so only the test from before covers what was removed.",
                if f.removed == 1 { "1 line".to_string() } else { format!("{} lines", f.removed) },
                f.path
            ),
        );
        found.path = Some(f.path.clone());
        out.push(found);
    }
}

/// Two findings that would share an id (the same break text on two lines)
/// get `-2`, `-3`, ... in file order, so each id names exactly one finding.
fn unique_ids(findings: &mut [Finding]) {
    let mut seen: Vec<String> = Vec::new();
    for f in findings.iter_mut() {
        let base = f.id.clone();
        let mut n = 1;
        while seen.contains(&f.id) {
            n += 1;
            f.id = format!("{base}-{n}");
        }
        seen.push(f.id.clone());
    }
}

/// Covered files with added lines the review never ran a break on.
fn unprobed(probed: &Probed, out: &mut Vec<Finding>) {
    let mut lines: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    for m in &probed.sampled {
        lines.entry(&m.file).or_default().0 += 1;
    }
    for m in &probed.not_tried {
        lines.entry(&m.file).or_default().1 += 1;
    }
    for (path, (picked, skipped)) in lines.iter().filter(|(_, (_, s))| *s > 0) {
        let mut f = finding(
            Kind::UnprobedChange,
            &[path, "not-tried"],
            format!("{skipped} of the {picked} breaks picked in {path} were not run (the review ran out of time, or the line had changed)."),
        );
        f.path = Some((*path).to_string());
        out.push(f);
    }
    for path in &probed.left_out {
        let mut f = finding(
            Kind::UnprobedChange,
            &[path, "left-out"],
            format!("This change adds code in {path}, which a claim depends on but its [claim.review] mutate leaves out, so the reviewer did not break it."),
        );
        f.path = Some(path.clone());
        out.push(f);
    }
    for path in &probed.candidates.unbreakable {
        let mut f = finding(
            Kind::UnprobedChange,
            &[path, "unbreakable"],
            format!("The reviewer found nothing in the lines added to {path} that its simple breaks can change, so that code was not tested this way."),
        );
        f.path = Some(path.clone());
        out.push(f);
    }
    let untried = probed
        .candidates
        .mutants
        .len()
        .saturating_sub(probed.sampled.len());
    if untried > 0 || probed.candidates.truncated {
        out.push(finding(
            Kind::UnprobedChange,
            &["sample"],
            format!(
                "The review tried {} of {}{} possible breaks; raise --max-mutants to try more.",
                probed.sampled.len(),
                probed.candidates.mutants.len(),
                if probed.candidates.truncated { "+" } else { "" }
            ),
        ));
    }
}
