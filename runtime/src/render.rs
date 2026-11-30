//! The report as plain text for people, and as JSON for the core to read.

use crate::judge::{ClaimResult, Report, Standing};

pub fn json(report: &Report) -> Result<String, String> {
    serde_json::to_string_pretty(report).map_err(|e| format!("report: {e}"))
}

pub fn text(report: &Report) -> String {
    let mut out = String::new();
    line(
        &mut out,
        format!("vibecheck runtime: {}\n", headline(report)),
    );
    for c in &report.claims {
        claim(&mut out, c);
    }
    let refused: Vec<_> = report.files.iter().filter(|f| !f.accepted).collect();
    line(
        &mut out,
        format!(
            "Evidence files: {} accepted, {} refused",
            report.files.len() - refused.len(),
            refused.len()
        ),
    );
    for f in refused {
        line(&mut out, format!("  refused {}: {}", f.name, f.detail));
    }
    for p in &report.problems {
        line(&mut out, format!("  problem: {p}"));
    }
    out.push_str(
        "\nNot shown by this run:\n  - that the probes check what each sentence says (the same agent wrote both)\n  - that the app recorded every request: counts are kept in memory for up to a minute and lost if a node crashes\n  - that no observations were deleted before export\n  - that a local or test record says anything about production\n",
    );
    out
}

fn headline(report: &Report) -> String {
    let count = |s| report.claims.iter().filter(|c| c.standing == s).count();
    let contradicted = count(Standing::Contradicted);
    if contradicted > 0 {
        return format!("{contradicted} claim(s) contradicted by the running app");
    }
    if !report.clean() {
        return "evidence refused or inconsistent".into();
    }
    let in_production = report
        .claims
        .iter()
        .filter(|c| {
            c.standing == Standing::Holding && c.decided_by.as_ref() == Some(&c.environment)
        })
        .count();
    format!(
        "{in_production} holding where they count, {} holding only elsewhere, {} not enough evidence, {} not observed",
        count(Standing::Holding) - in_production,
        count(Standing::NotEnough),
        count(Standing::NotObserved)
    )
}

fn claim(out: &mut String, c: &ClaimResult) {
    let mark = match c.standing {
        Standing::Contradicted => "✗ CONTRADICTED",
        Standing::Holding if c.decided_by.as_ref() == Some(&c.environment) => "✓ holding",
        Standing::Holding => "✓ holding, but not where it counts",
        Standing::NotEnough => "? not enough evidence",
        Standing::NotObserved => "- not observed",
    };
    let by = c
        .decided_by
        .as_deref()
        .map(|e| format!(" (in {e})"))
        .unwrap_or_default();
    line(out, format!("{mark}{by}  {}\n  {}", c.id, c.says));
    for (env, s) in &c.environments {
        line(
            out,
            format!(
                "    {env}: {} checks, {} did not hold; {} as worded now (needs {})",
                s.checked, s.violated, s.checked_as_worded, c.min_checks
            ),
        );
        if !s.probes_missing.is_empty() {
            line(
                out,
                format!("      no report from: {}", s.probes_missing.join(", ")),
            );
        }
        if s.reworded > 0 {
            line(
                out,
                format!(
                    "      {} observations from code that worded it differently",
                    s.reworded
                ),
            );
        }
        for (release, r) in &s.releases {
            let dirty = if r.source_dirty {
                ", uncommitted changes"
            } else {
                ""
            };
            let short = release.get(..12).unwrap_or(release);
            line(
                out,
                format!(
                    "      release {short}{dirty}: {} checks, {} did not hold",
                    r.checked, r.violated
                ),
            );
        }
    }
    for n in &c.not_covered {
        line(out, format!("    not covered: {n}"));
    }
    out.push('\n');
}

fn line(out: &mut String, text: String) {
    out.push_str(&text);
    out.push('\n');
}
