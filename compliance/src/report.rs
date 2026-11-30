//! The auditor-readable report and the pack's README.

use crate::collect::{Checked, Collected, Status};
use crate::controls::{Catalog, Fact, Facts, Judged, Level};
use crate::pack::{counted, PackInput};

pub fn render(
    input: &PackInput<'_>,
    facts: &Facts,
    catalog: &Catalog,
    judged: &[Judged],
) -> String {
    let c = input.collected;
    let mut o = String::new();
    let o = &mut o;
    let count = |s: Status| c.commits.iter().filter(|x| x.status == s).count();
    line(o, "# Change evidence report\n");
    line(
        o,
        &format!(
        "Repository: {} (as git reports it; self-reported)  \nRange: `{}..{}`  \nGenerated: {}\n",
        input.repo_url.as_deref().unwrap_or("(no origin remote)"),
        input.base,
        input.head,
        input.generated_at
    ),
    );
    line(o, "## In short\n");
    line(o, &format!(
        "{} commits in the range. {} have passing checks on their exact code, {} failed, {} have runs that disagree, and {} have no accepted evidence.\n",
        c.commits.len(),
        count(Status::Verified),
        count(Status::Failed),
        count(Status::Inconsistent),
        count(Status::NoEvidence)
    ));
    line(o, "This report shows **what ran on each change and what it printed**, in a form anyone can re-check offline with `python3 verify.py`. \
It does **not** show that a person reviewed or approved any change, that the checks test the right things, or that the records were \
made by anyone other than the agent that wrote the code. The section \"What this evidence does not show\" lists every limit.\n");
    facts_section(o, facts, input);
    controls_section(o, catalog, judged);
    commits_section(o, input);
    runs_section(o, input);
    claims_section(o, input);
    rejected_section(o, input);
    limits_section(o, input);
    o.clone()
}

fn facts_section(o: &mut String, facts: &Facts, input: &PackInput<'_>) {
    line(o, "## What this pack establishes\n");
    for f in Fact::ALL {
        let mark = if facts.holds(f) { "yes" } else { "**no**" };
        line(o, &format!("- {mark}: {}", f.plain()));
    }
    if !input.trust.strict() {
        line(o, "\nThe export was run without pinned producer keys, so a record signed by any key was accepted. \
To rely on who signed, re-run the export with `--trusted-key` for each key you expect.");
    }
    o.push('\n');
}

fn controls_section(o: &mut String, catalog: &Catalog, judged: &[Judged]) {
    line(o, "## Controls\n");
    line(o, "Each line is one requirement, in our words, with its source. \"Shown\" means this pack's evidence addresses it directly; \
\"partly shown\" means it helps but the requirement asks for more; \"not shown\" means look elsewhere. Requirements are paraphrased, \
not quoted, and this is not legal advice.\n");
    for fw in &catalog.framework {
        line(o, &format!("### {}\n", fw.name));
        line(o, &format!("Human sign-off: {}\n", fw.human_sign_off));
        line(
            o,
            "| Requirement | This pack | Shows | Does not show |\n|---|---|---|---|",
        );
        for j in judged.iter().filter(|j| j.framework == fw.id) {
            let mut level = j.level.plain().to_string();
            if j.level < j.ceiling {
                let why: Vec<&str> = j.missing.iter().map(|f| f.plain()).collect();
                level = format!(
                    "{level} (would be {} if {})",
                    j.ceiling.plain(),
                    why.join("; ")
                );
            }
            if j.level == Level::Supported {
                level = format!("**{level}**");
            }
            line(
                o,
                &format!(
                    "| [{}]({}): {} | {} | {} | {} |",
                    cell(&j.id),
                    j.source,
                    cell(&j.requires),
                    cell(&level),
                    cell(&j.shows),
                    cell(&j.does_not_show.join("; "))
                ),
            );
        }
        o.push('\n');
    }
}

fn commits_section(o: &mut String, input: &PackInput<'_>) {
    let c = input.collected;
    line(o, "## Every change\n");
    line(o, "Author, date and message are what git records, typed by whoever committed. \"Records only\" commits add vibecheck's own \
records and leave the code as it was.\n");
    line(o, "| Commit | Code (tree) | Author (self-reported) | Message | Evidence |\n|---|---|---|---|---|");
    for x in &c.commits {
        let mut status = x.status.plain().to_string();
        if x.records_only {
            status = format!("records only; {status}");
        }
        if !x.accepted.is_empty() {
            status = format!(
                "{status} ({} run{})",
                x.accepted.len(),
                if x.accepted.len() == 1 { "" } else { "s" }
            );
        }
        line(
            o,
            &format!(
                "| `{}` | `{}` | {} | {} | {} |",
                &x.info.id[..12],
                &x.tree[..12],
                cell(&x.info.author),
                cell(&x.info.subject),
                cell(&status)
            ),
        );
    }
    o.push('\n');
}

fn runs_section(o: &mut String, input: &PackInput<'_>) {
    let c = input.collected;
    line(o, "### Runs counted\n");
    line(
        o,
        "| Record | Code (tree) | Result | Checks | Finished | Signer | Ledger |\n|---|---|---|---|---|---|---|",
    );
    for (sha, b, signer) in counted(c) {
        let checks: Vec<String> = b
            .checks
            .iter()
            .map(|s| {
                let ok = s.exit_code == Some(0) && !s.timed_out && !s.log_limit_exceeded;
                format!("{} {}", s.id, if ok { "ok" } else { "FAILED" })
            })
            .collect();
        let who = match signer {
            vibecheck_core::keys::Signer::Unvouched => "key not pinned",
            _ => "pinned key",
        };
        let ledger = ledger_cell(c.evidence.iter().find(|e| e.sha256 == sha));
        line(
            o,
            &format!(
                "| `{}` | `{}` | {} | {} | {} | `{}` ({who}) | {} |",
                &sha[..12],
                &b.subject.tree_hash[..12],
                b.result.as_str(),
                cell(&checks.join(", ")),
                b.finished_at,
                &b.signature.key_id[..12],
                cell(&ledger)
            ),
        );
    }
    o.push('\n');
}

/// What the ledger did for one counted run, for the runs table.
fn ledger_cell(e: Option<&crate::collect::Evidence>) -> String {
    let failed = e.map_or(0, |e| e.failed_attempts());
    let said = match e.and_then(|e| e.countersigned()) {
        Some(r) => {
            format!(
                "countersigned by `{}` at {} (checked: {}); {}",
                &r.ledger_key_id[..12],
                r.received_at,
                r.ledger_checked.join(", "),
                match &r.rerun {
                    Some((o, why)) if o == "agrees" =>
                        format!("re-run by the ledger: agrees ({why})"),
                    Some((o, why)) if o == "disagrees" => {
                        format!("**re-run by the ledger: DISAGREES, counted as failed** ({why})")
                    }
                    Some((_, why)) => format!("not re-run: the ledger could not run it ({why})"),
                    None => "not re-run".to_string(),
                }
            ) + &match failed {
                0 => String::new(),
                n => {
                    format!("; {n} earlier re-run attempt(s) could not run (receipts in attempts/)")
                }
            }
        }
        None => "self-signed only".to_string(),
    };
    said
}

/// Every per-claim evidence record and every counted run's claim states.
fn claims_section(o: &mut String, input: &PackInput<'_>) {
    let c = input.collected;
    line(o, "## Each claim\n");
    line(o, "Claim states come from the gate's own claim graph at each run's exact code, with every evidence record checked by the same checker the gate uses. Trust is shown beside each record and never rounded up.\n");
    if c.runs.is_empty() {
        line(o, "No counted run has claims.\n");
    }
    for (sha, r) in &c.runs {
        line(o, &format!("### Run `{}`\n", &sha[..12]));
        line(
            o,
            "| Claim | State | Counted evidence | Still missing |\n|---|---|---|---|",
        );
        for v in &r.views {
            let ev: Vec<String> = v
                .counted
                .iter()
                .map(|e| {
                    format!(
                        "{} {} {} ({})",
                        e.kind,
                        e.outcome,
                        e.strength.as_deref().unwrap_or("-"),
                        e.trust
                    )
                })
                .collect();
            line(
                o,
                &format!(
                    "| {} | {} | {} | {} |",
                    cell(&v.id),
                    v.state,
                    cell(&ev.join("; ")),
                    cell(&v.missing.join("; "))
                ),
            );
        }
        o.push('\n');
    }
    records_section(o, c);
}

/// The records found at the head that do not check out, then each
/// retirement with its reason, loud when the record said broken or cannot be
/// checked.
fn records_section(o: &mut String, c: &crate::collect::Collected) {
    let bad: Vec<String> = c
        .records
        .iter()
        .filter(|r| r.retired.is_none())
        .filter_map(|r| {
            r.verdict
                .as_ref()
                .err()
                .map(|why| format!("- `{}`: {}", r.found_at, cell(why)))
        })
        .collect();
    let retired = c.records.iter().filter(|r| r.retired.is_some()).count();
    let live = c.records.len() - retired;
    line(
        o,
        &format!(
            "{} evidence records found at the head, {} check out.{}\n",
            live,
            live - bad.len(),
            if bad.is_empty() {
                ""
            } else {
                " These do not, and count for nothing:"
            }
        ),
    );
    for b in bad {
        line(o, &b);
    }
    if !c.records.is_empty() {
        o.push('\n');
    }
    let retired: Vec<String> = c
        .records
        .iter()
        .filter_map(|r| r.retired_line().map(|l| format!("- {}", cell(&l))))
        .collect();
    if retired.is_empty() {
        return;
    }
    line(
        o,
        &format!(
            "{} records were retired (moved to .vibecheck/retired/ with a reason). A retired record never counts as holding; one that checks out and says broken still counts as broken:\n",
            retired.len()
        ),
    );
    for r in retired {
        line(o, &r);
    }
    o.push('\n');
}

fn rejected_section(o: &mut String, input: &PackInput<'_>) {
    let rejected: Vec<_> = input
        .collected
        .evidence
        .iter()
        .filter_map(|e| match &e.verdict {
            Checked::Rejected { reason, .. } => Some((e, reason)),
            Checked::Accepted { .. } => None,
        })
        .collect();
    line(o, "## Records found and not counted\n");
    if rejected.is_empty() {
        line(o, "None.\n");
        return;
    }
    for (e, reason) in rejected {
        line(
            o,
            &format!(
                "- `{}` at {}: {}",
                &e.sha256[..12],
                e.sources.join(", "),
                cell(reason)
            ),
        );
    }
    o.push('\n');
}

/// Who ran the checks, from each counted run's own receipt: which runs a
/// pinned ledger re-ran (and what it found), which it only countersigned,
/// and which rest on the agent's signature alone.
fn ledger_line(c: &Collected) -> String {
    let counted = counted(c);
    if counted.is_empty() {
        return "Who ran any checks: no run is counted.".to_string();
    }
    // agreed, disagreed, could not run, countersigned only, neither
    let mut groups: [Vec<String>; 5] = Default::default();
    for (sha, _, _) in &counted {
        let evidence = c.evidence.iter().find(|e| e.sha256 == *sha);
        let receipt = evidence.and_then(|e| e.countersigned());
        let group = match receipt.map(|r| r.rerun.as_ref().map(|(o, _)| o.as_str())) {
            Some(Some("agrees")) => 0,
            Some(Some("disagrees")) => 1,
            Some(Some(_)) => 2,
            Some(None) => 3,
            None => 4,
        };
        let failed = evidence.map_or(0, |e| e.failed_attempts());
        groups[group].push(match failed {
            0 => sha[..12].to_string(),
            n => format!(
                "{} after {n} earlier re-run{} that could not run",
                &sha[..12],
                if n == 1 { "" } else { "s" }
            ),
        });
    }
    let says = [
        "a ledger whose key you pinned re-ran itself and agreed: the same code gave the same result on the ledger's machine, under its own account, though its toolchain, network and caches can differ from the agent's",
        "a pinned ledger re-ran and got a different result, so they count as failed",
        "a pinned ledger tried to re-run and could not, so they rest on its countersignature alone",
        "a pinned ledger countersigned without re-running: that shows when it received each one and that it has not changed since, not who ran it",
        "no pinned ledger countersigned: they rest on the agent's signature alone",
    ];
    let parts: Vec<String> = groups
        .iter()
        .zip(says)
        .filter(|(ids, _)| !ids.is_empty())
        .map(|(ids, says)| format!("{} ({}) {says}", ids.len(), ids.join(", ")))
        .collect();
    let all_agreed = groups[0].len() == counted.len();
    format!(
        "Who ran the checks{}. The signing key sits on the machine the agent uses, so anything with that key could have signed these records, and the agent chose what the checks are. Of the {} counted run{}, {}.",
        if all_agreed {
            " beyond the ledger's re-runs"
        } else {
            ", for every run no pinned ledger re-ran and agreed on"
        },
        counted.len(),
        if counted.len() == 1 { "" } else { "s" },
        parts.join("; ")
    )
}

fn limits_section(o: &mut String, input: &PackInput<'_>) {
    line(o, "## What this evidence does not show\n");
    let mut lines = vec![
        ledger_line(input.collected),
        "That any person reviewed or approved any change. vibecheck does not record approvals; take them from the code host.".to_string(),
        "That the checks are meaningful. A test that asserts nothing still passes, and a check's kind label is whatever the repo wrote.".to_string(),
        "That each change does what it was meant to. At most, that a claim's test failed before the change and passes after; the agent wrote both the sentence and the test.".to_string(),
        "That the environment matched production or CI. The global toolchain, the network and shared caches can differ.".to_string(),
        "That this code was deployed. The pack has no deploy records.".to_string(),
        "That the range is complete. Only commits in base..head are examined, and a pack can be withheld or made again; only a ledger would prevent that.".to_string(),
        "Times, author names, commit messages, the repo URL and agent session ids, which are self-reported.".to_string(),
    ];
    lines.extend(claim_limits(input.collected));
    let configs: Vec<&str> = counted(input.collected)
        .iter()
        .filter(|(_, b, _)| b.change.config_changed)
        .map(|(s, _, _)| &s[..12])
        .collect();
    if !configs.is_empty() {
        lines.push(format!(
            "That changes to the check config did not weaken the checks. These runs flag such a change: {}. A person should read it.",
            configs.join(", ")
        ));
    }
    let skipped: Vec<String> = counted(input.collected)
        .iter()
        .filter(|(_, b, _)| !b.skipped.is_empty())
        .map(|(s, b, _)| {
            let ids: Vec<&str> = b.skipped.iter().map(|k| k.id.as_str()).collect();
            format!("{} in run {}", ids.join(", "), &s[..12])
        })
        .collect();
    if !skipped.is_empty() {
        lines.push(format!(
            "Anything about checks that did not run because none of the files they list changed: {}. They count for nothing; the pack re-checks that each skip followed the rule (the check config did not change and no changed file matches the check's list), but the list is the repo's guess at what the check depends on.",
            skipped.join("; ")
        ));
    }
    let c = input.collected;
    let bad = c.records.iter().filter(|r| r.unchecked()).count();
    if bad > 0 {
        lines.push(format!(
            "Anything in the {bad} evidence records under .vibecheck/evidence/ that do not check out (listed under \"Each claim\"). Any of them might be one that says a claim is broken, so a run does not count as shown while one is there, unless it says (read without checking) it is about another wording or other dependencies of a claim at that run's code, so it could not count there anyway. What such a record says about itself is not checked."
        ));
    }
    let retired_unchecked: Vec<&str> = c
        .records
        .iter()
        .filter(|r| r.retired.is_some() && r.verdict.is_err())
        .map(|r| r.found_at.as_str())
        .collect();
    if !retired_unchecked.is_empty() {
        lines.push(format!(
            "What these retired records said: {}. They cannot be checked, so any of them might have said broken, and nothing reads them now. Retiring takes only a reason; whether the reason is true is not checked.",
            retired_unchecked.join(", ")
        ));
    } else if c.records.iter().any(|r| r.retired.is_some()) {
        lines.push("That each retirement's reason is true. Retiring takes only a reason, and the pack shows it as written.".to_string());
    }
    if c.records
        .iter()
        .any(|r| r.valid().is_some_and(|v| v.kind == "runtime"))
    {
        lines.push("That a runtime record's app key is the one the repo lists for its environment. The pack checks each source's app signature against the key it carries, not against the repo's key list; vibecheck evidence add checks that.".to_string());
    }
    for l in lines {
        line(o, &format!("- {l}"));
    }
    o.push('\n');
}

/// What the per-claim evidence leaves unshown, run by run.
fn claim_limits(c: &crate::collect::Collected) -> Vec<String> {
    let mut lines = Vec::new();
    let old: Vec<String> = c
        .runs
        .iter()
        .filter_map(|(s, r)| {
            let ids = r.still_old_cases_only();
            (!ids.is_empty()).then(|| format!("{} in run {}", ids.join(", "), &s[..12]))
        })
        .collect();
    if !old.is_empty() {
        lines.push(format!(
            "That the change kept these claims: {}. Each one's test still passes, but the change touched code the claim depends on, so the pass covers only the cases the test already had (old cases only), and no other evidence at that code (such as a review) makes up for it. They count as not shown for the change.",
            old.join("; ")
        ));
    }
    let cleared: Vec<String> = c
        .runs
        .iter()
        .filter_map(|(s, r)| {
            let ids = r.cleared();
            (!ids.is_empty()).then(|| format!("{} in run {}", ids.join(", "), &s[..12]))
        })
        .collect();
    if !cleared.is_empty() {
        lines.push(format!(
            "That the old test cases cover what the change did to these claims: {}. Their tests held only for old cases; other evidence at that exact code (listed under \"Each claim\") makes up for it, and that evidence has its own limits, listed with it.",
            cleared.join("; ")
        ));
    }
    let broken: Vec<String> = c
        .runs
        .iter()
        .filter_map(|(s, r)| {
            let ids = r.broken();
            (!ids.is_empty()).then(|| format!("{} in run {}", ids.join(", "), &s[..12]))
        })
        .collect();
    if !broken.is_empty() {
        lines.push(format!(
            "That these claims hold: {}. A valid evidence record at that code says they do not, which outweighs any passing run.",
            broken.join("; ")
        ));
    }
    lines
}

fn line(o: &mut String, s: &str) {
    o.push_str(s);
    o.push('\n');
}

fn cell(s: &str) -> String {
    s.replace('|', "\\|").replace('\n', " ")
}

pub fn readme() -> String {
    "# vibecheck audit pack

This folder is evidence about a range of code changes, and everything needed to check it without vibecheck.

- `report.md`: the readable report. Start here.
- `controls.json`: each SOC 2, HIPAA, ISO 27001, FDA, EU AI Act, EU CRA, SLSA and insurer requirement, and what this pack shows for it.
- `commits.json`: every commit in the range, the code it holds, and which records cover it.
- `evidence/<sha256>/`: each vibecheck record (`attestation.json`, signed by whoever ran the checks) with its full logs.
- `attestations/` and `attestations.intoto.jsonl`: the same evidence as in-toto statements in DSSE envelopes:
  a vibecheck run statement carrying the signed record, an in-toto test-result, and SLSA provenance for the record.
- `manifest.json` and `manifest.dsse.json`: the SHA-256 of every file, signed by the exporter key in `exporter.pub`.

## Checking it

    python3 verify.py .                    # needs only Python 3.8+
    python3 verify.py . --exporter-key K   # also require that the exporter is K (base64 ed25519)
    python3 verify.py . --producer-key K   # only count records signed by K (repeatable)
    python3 verify.py . --ledger-key L     # only count receipts from ledger key L (repeatable)
    python3 verify.py . --repo /path/to/clone   # also check each commit's code against git

It re-checks every signature and hash, recomputes every pass or fail from the recorded exit codes,
recomputes each commit's status and the control results, and fails on any file it did not expect.
Without `--repo` it cannot confirm that a commit id holds the code listed for it; with `--repo` it can.

The exporter's signature shows who assembled the pack and that nothing changed since. It does not make the
evidence stronger: see \"What this evidence does not show\" in `report.md`.
"
    .to_string()
}

#[cfg(test)]
#[path = "report_ledger_tests.rs"]
mod ledger_tests;
