//! `vibecheck show`: a human-readable or Markdown summary of a bundle.

use std::path::PathBuf;

use crate::bundle::{
    failed_before, holds, succeeded, Attestation, ClaimsRecord, KeptRecord, StepRecord, Verdict,
    BUNDLE_FILE,
};
use crate::flow::{absolute, internal, load_trust, stopped, Exit, Stop, EXIT_PASS};
use crate::keys::Signer;
use crate::limits::MAX_BUNDLE_BYTES;
use crate::screen::{screen, Style};
use crate::traits::World;
use crate::validate::{check_bundle, parse_strict};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShowArgs {
    pub bundle: PathBuf,
    pub markdown: bool,
    pub style: Style,
}

pub fn run(w: &World, args: &ShowArgs) -> Exit {
    match show(w, args) {
        Ok(text) => Exit {
            code: EXIT_PASS,
            stdout: text,
        },
        Err(stop) => stopped(w, &stop),
    }
}

fn show(w: &World, args: &ShowArgs) -> Result<String, Stop> {
    let cwd = w.fs.current_dir().map_err(internal)?;
    let path = absolute(&cwd, &args.bundle)?;
    let inside = path.join(BUNDLE_FILE);
    let file = if w.fs.exists(&inside).map_err(internal)? {
        inside
    } else {
        path
    };
    let bytes =
        w.fs.read(&file, MAX_BUNDLE_BYTES)
            .map_err(|e| Stop::Usage(format!("{}: {e}", file.display())))?;
    let (_, bundle) = parse_strict(&bytes).map_err(Stop::Usage)?;
    let trust = load_trust(w, &[])?;
    let signature = match check_bundle(&bytes, &trust) {
        Ok(b) => format!(
            "{}; logs and tree not checked (run vibecheck validate)",
            signer_text(trust.signer(&b.signature.key_id))
        ),
        Err(e) => format!("NOT VALID: {e}"),
    };
    Ok(if args.markdown {
        markdown(
            &bundle,
            &signature,
            &format!(
                "vibecheck validate {} --commit {}",
                file.display(),
                crate::flow::evidence::short(&bundle.subject.head_commit)
            ),
        )
    } else {
        screen(args.style, &summary(&bundle, Some(&signature), &[]))
    })
}

pub fn step_status(s: &StepRecord) -> String {
    if s.timed_out {
        return "timed out".into();
    }
    if s.log_limit_exceeded {
        return "log too large".into();
    }
    match (s.exit_code, s.signal) {
        (Some(0), _) => "ok".into(),
        (Some(code), _) => format!("exit {code}"),
        (None, Some(sig)) => format!("signal {sig}"),
        (None, None) => "no exit code".into(),
    }
}

fn seconds(ms: u64) -> String {
    format!("{}.{}s", ms / 1000, (ms % 1000) / 100)
}

/// The headline: what the run shows about the change, in plain words.
pub fn headline(b: &Attestation) -> String {
    match (&b.claims, b.result) {
        (Some(c), Verdict::Pass) => {
            let old = c.old_cases_only();
            match c.evidence {
                // Never the clean "nothing else broke" while a claim's pass
                // covers only its old cases.
                Some(e) if !old.is_empty() => format!(
                    "PASSED, {}; but {}, so this change is not proven to keep {}: {}",
                    match e {
                        crate::bundle::EvidenceKind::Shown => "change shown",
                        _ => "no new claim",
                    },
                    if old.len() == 1 {
                        "1 claim holds only for its old cases".to_string()
                    } else {
                        format!("{} claims hold only for their old cases", old.len())
                    },
                    if old.len() == 1 { "it" } else { "them" },
                    first_few(&old)
                ),
                Some(e) => format!("PASSED, {}", e.headline()),
                None => "PASSED".into(),
            }
        }
        (_, Verdict::Pass) => "PASSED".into(),
        (_, Verdict::Fail) => "FAILED".into(),
    }
}

/// Up to three claim ids, then how many more and where to see them all, so
/// a change that touches many claims still fits on one line.
pub fn first_few(ids: &[&str]) -> String {
    const SHOWN: usize = 3;
    if ids.len() <= SHOWN {
        return ids.join(", ");
    }
    format!(
        "{} and {} more (vibecheck explain lists them)",
        ids[..SHOWN].join(", "),
        ids.len() - SHOWN
    )
}

/// Each claim the run checked, with why it counts or not. A new claim whose
/// id is in `again` is one main already has, which this run compared with an
/// older base to show again.
pub fn claims_text(b: &Attestation, again: &[String]) -> String {
    let Some(c) = &b.claims else {
        return String::new();
    };
    let mut out = String::new();
    for n in &c.new {
        let shown = failed_before(c, n) && succeeded(&n.after);
        let name = match (again.contains(&n.id), shown) {
            (false, _) => format!("new claim {}", n.id),
            (true, true) => format!("claim {} shown again", n.id),
            (true, false) => format!("claim {}, already on main, not shown again", n.id),
        };
        out.push_str(&format!(
            "  {} {name}: {}\n",
            if shown {
                "[+] SHOWN / SELF-SIGNED "
            } else {
                "[X] NOT SHOWN           "
            },
            n.says
        ));
        let before = match &n.matched_line {
            Some(l) if failed_before(c, n) => format!("failed, as it should: {l}"),
            _ if !c.base_unchanged => {
                "the base copy changed while it ran, so this proves nothing".into()
            }
            _ if !c.base_setup.iter().all(succeeded) => {
                "the base copy's setup failed, so this proves nothing".into()
            }
            _ if n.before.exit_code == Some(0) => {
                "PASSED, so the test doesn't test the change".into()
            }
            _ => format!(
                "{} without {:?} in its log, so it crashed rather than failed a check",
                step_status(&n.before),
                n.fails_with
            ),
        };
        out.push_str(&format!("      before (base)  {before}\n"));
        out.push_str(&format!("      after          {}\n", step_status(&n.after)));
    }
    for k in &c.kept {
        out.push_str(&kept_text(c, k));
    }
    if c.new.is_empty() {
        match &c.reason {
            Some(r) => out.push_str(&format!("  no new claim: {r}\n")),
            None if c.set_up => out.push_str(
                "  no new claim and no reason: add a claim, or pass --nothing-to-show \"<why>\"\n",
            ),
            None => {}
        }
    }
    for f in c.flags() {
        out.push_str(&format!("  [!] FLAG: {f}; a person should look at this\n"));
    }
    out
}

/// A kept claim's line, and what its passing does not cover.
/// What to do when a kept claim broke, in one line.
fn next_line(k: &KeptRecord) -> &'static str {
    if holds(k) {
        ""
    } else if succeeded(&k.after) {
        "      next: the test from before this change fails on it; make that test pass again\n"
    } else {
        "      next: its test fails on this change; read it with vibecheck logs\n"
    }
}

fn kept_text(c: &ClaimsRecord, k: &KeptRecord) -> String {
    let mut out = String::new();
    let shown = k.shown_again(c);
    let state = if k.old_cases_only(c) {
        "[o] HOLDS FOR OLD CASES ONLY  CHECKED / SELF-SIGNED"
    } else if shown {
        "[+] SHOWN AGAIN / SELF-SIGNED  "
    } else if holds(k) {
        "[+] HOLDS  CHECKED / SELF-SIGNED"
    } else if succeeded(&k.after) {
        "[X] BROKEN (old test fails now) "
    } else {
        "[X] BROKEN (test fails now)     "
    };
    let added = if k.added {
        " (added as already true)"
    } else {
        ""
    };
    out.push_str(&format!("  {state} claim {}{added}: {}\n", k.id, k.says));
    if let Some(r) = &k.rerun {
        let before = if shown {
            format!(
                "failed, as it should: {}",
                r.matched_line.as_deref().unwrap_or_default()
            )
        } else if k.edited_failed_on_old_code(c) {
            // It did fail the right way; the claim is refused because it
            // does not hold on the new code, so say that instead.
            let why = if succeeded(&k.after) {
                "its old test fails on the new code"
            } else {
                "its test fails on the new code"
            };
            format!(
                "failed, as it should: {}; but {why}, so it is not shown again",
                r.matched_line.as_deref().unwrap_or_default()
            )
        } else if succeeded(&r.before) {
            "passed on the code before this change, so it shows nothing about the change"
                .to_string()
        } else {
            format!(
                "failed ({}) but without printing {:?}, so it shows nothing about the change",
                step_status(&r.before),
                r.fails_with
            )
        };
        let place = match &r.origin {
            Some(o) => format!(
                "on {} (before the behavior, from its last shown record)",
                o.commit.get(..12).unwrap_or(&o.commit)
            ),
            None => "on the base".to_string(),
        };
        out.push_str(&format!("      edited test {place}  {before}\n"));
    }
    out.push_str(next_line(k));
    if k.touched_count > 0 && !shown && holds(k) {
        let more = k.touched_count - k.touched.len() as u64;
        let more = if more > 0 {
            format!(" and {more} more")
        } else {
            String::new()
        };
        out.push_str(&format!(
            "      this change touched code it depends on: {}{more}; its test passing \
             shows only the cases it already had, not that new code there keeps it\n",
            k.touched.join(", ")
        ));
    }
    out
}

pub fn summary(b: &Attestation, signature: Option<&str>, again: &[String]) -> String {
    let mut out = format!("vibecheck: {}\n", headline(b));
    let c = &b.change;
    out.push_str(&format!(
        "  {} compared with {}: {} files, +{} -{}",
        crate::flow::evidence::short(&b.subject.head_commit),
        crate::flow::evidence::short(&b.subject.base_commit),
        c.files_changed,
        c.insertions,
        c.deletions
    ));
    out.push_str(if c.config_changed {
        "; vibecheck.toml CHANGED, review it\n"
    } else {
        "\n"
    });
    if let Some(sig) = signature {
        out.push_str(&format!("  signature: {sig}\n"));
    }
    // Names padded to the longest, so every column lines up.
    let w = b
        .setup
        .iter()
        .chain(b.checks.iter())
        .map(|s| s.id.chars().count())
        .chain(b.skipped.iter().map(|s| s.id.chars().count()))
        .max()
        .unwrap_or(0)
        .max(12);
    for s in b.setup.iter().chain(b.checks.iter()) {
        let req = if s.required { "required" } else { "optional" };
        out.push_str(&format!(
            "  {:<w$} {:<13} {:>8}  {req}  {}\n",
            s.id,
            step_status(s),
            seconds(s.duration_ms),
            s.log_path
        ));
    }
    for s in &b.skipped {
        let req = if s.required { "required" } else { "optional" };
        out.push_str(&format!(
            "  {:<w$} {:<13} {:>8}  {req}  none changed: {}\n",
            s.id,
            "SKIPPED",
            "-",
            s.when_changed.join(", ")
        ));
    }
    out.push_str(&claims_text(b, again));
    out.push_str(&not_proven_here(b));
    out
}

/// What no run proves, said on every one. Run and lookup views leave these
/// out and point to `vibecheck explain`, which lists them with the rest.
pub const EVERY_RUN: [&str; 4] = [
    "that the tests test anything (one that asserts nothing still passes)",
    "that nobody holding this machine's signing key forged the record",
    "that this machine matches CI (tools, network and caches can differ)",
    "who ran it: the run says so itself",
];

/// The not-proven line for kept claims whose code the change touched, before their ids.
const TOUCHED: &str = "that new code this change added to what a claim depends on keeps it: ";

/// The not-proven lines particular to this run, and where the rest are.
pub fn not_proven_here(b: &Attestation) -> String {
    let mut out = String::new();
    for l in not_proven(b).lines() {
        let own = l
            .strip_prefix("  - ")
            .is_some_and(|t| !EVERY_RUN.contains(&t));
        match l.strip_prefix("  - ").and_then(|t| t.strip_prefix(TOUCHED)) {
            // explain lists every claim; here, a few and how many more.
            Some(ids) => {
                let ids: Vec<&str> = ids.split(", ").collect();
                out.push_str(&format!("  - {TOUCHED}{}\n", first_few(&ids)));
            }
            None if own => out.push_str(&format!("{l}\n")),
            None => {}
        }
    }
    if !out.is_empty() {
        out.insert_str(0, "not proven:\n");
    }
    out.push_str("not proven by any run: vibecheck explain lists it\n");
    out
}

/// Who signed, as far as this machine can tell.
pub fn signer_text(signer: Signer) -> &'static str {
    match signer {
        Signer::Own => "signed by this machine's own key",
        Signer::Listed => "signed by a key in your trusted keys",
        Signer::Unvouched => {
            "signed by a key nobody vouched for: who made this record is not proven"
        }
    }
}

pub fn signer_line(key_id: &str, signer: Signer) -> String {
    format!("signer: key {key_id}, {}\n", signer_text(signer))
}

/// Principle 4: the bundle's own limits, stated every time it is shown.
pub fn not_proven(b: &Attestation) -> String {
    let mut lines: Vec<String> = EVERY_RUN[..3].iter().map(|l| (*l).to_string()).collect();
    if !b.environment.caches_shared.is_empty() {
        lines.push(format!(
            "that shared caches were not stale: {}",
            b.environment.caches_shared.join(", ")
        ));
    }
    lines.extend(crate::flow::global_settings::not_proven_line(
        &b.environment.global_settings_changed,
    ));
    lines.push(EVERY_RUN[3].to_string());
    if b.change.config_changed {
        lines.push("that the change to vibecheck.toml did not weaken the checks".to_string());
    }
    if !b.skipped.is_empty() {
        let ids: Vec<&str> = b.skipped.iter().map(|s| s.id.as_str()).collect();
        lines.push(format!(
            "anything about the checks skipped because none of their files changed: {} \
             (their file lists are the repo's guess at what they depend on)",
            ids.join(", ")
        ));
    }
    if let Some(c) = &b.claims {
        if !c.new.is_empty() || !c.kept.is_empty() {
            lines.push(
                "that each claim's test checks what its sentence says (the same agent wrote both)"
                    .to_string(),
            );
        }
        let touched: Vec<&str> = c
            .kept
            .iter()
            .filter(|k| k.touched_count > 0)
            .map(|k| k.id.as_str())
            .collect();
        if !touched.is_empty() {
            lines.push(format!("{TOUCHED}{}", touched.join(", ")));
        }
        if c.reason.is_some() {
            lines.push(
                "that the change really has nothing to show (the reason is not checked)"
                    .to_string(),
            );
        }
        // A reason says there is nothing to show; the line above covers it.
        if c.evidence != Some(crate::bundle::EvidenceKind::Shown) && c.reason.is_none() {
            lines.push("that the change does what it was meant to do".to_string());
        }
    }
    let mut out = "not proven:\n".to_string();
    for l in lines {
        out.push_str(&format!("  - {l}\n"));
    }
    out
}

pub fn markdown(b: &Attestation, signature: &str, check_it: &str) -> String {
    let mut out = format!("### vibecheck: {}\n\n", headline(b));
    out.push_str(&format!(
        "`{}` compared with `{}`. {} files changed, +{} -{}.\n\n",
        crate::flow::evidence::short(&b.subject.head_commit),
        crate::flow::evidence::short(&b.subject.base_commit),
        b.change.files_changed,
        b.change.insertions,
        b.change.deletions
    ));
    if b.change.config_changed {
        out.push_str("**`vibecheck.toml` changed in this change. Review it.**\n\n");
    }
    out.push_str("| Check | Kind | Required | Result | Time |\n|---|---|---|---|---|\n");
    for s in b.setup.iter().chain(b.checks.iter()) {
        let req = if s.required { "yes" } else { "no" };
        out.push_str(&format!(
            "| `{}` | {} | {req} | {} | {} |\n",
            s.id,
            s.kind,
            step_status(s),
            seconds(s.duration_ms)
        ));
    }
    for s in &b.skipped {
        let req = if s.required { "yes" } else { "no" };
        out.push_str(&format!(
            "| `{}` | {} | {req} | **skipped**: none changed of {} | - |\n",
            s.id,
            s.kind,
            s.when_changed.join(", ")
        ));
    }
    let claims = claims_text(b, &[]);
    if !claims.is_empty() {
        out.push_str(&format!("\n```text\n{claims}```\n"));
    }
    out.push_str(&format!("\nSignature: {signature}.\n\n"));
    out.push_str(
        &not_proven(b)
            .replace("  - ", "- ")
            .replace("not proven:", "Not proven:"),
    );
    out.push_str(&format!("\nCheck it: `{check_it}`\n"));
    out
}
