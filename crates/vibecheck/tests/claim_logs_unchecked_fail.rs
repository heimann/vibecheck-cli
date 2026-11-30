//! Claim `logs-shows-a-failed-runs-log-labelled` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

#[test]
fn a_run_a_formatter_failed_still_shows_its_log_marked_as_unchecked() {
    // A check that edits a tracked file, as a formatter does, and fails.
    let config = "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"fmt\"\n\
                  kind = \"lint\"\nrun = \"echo would reformat a.txt; echo b >> a.txt; exit 1\"\n\
                  required = true\n";
    let r = Repo::new("logs-unchecked", &[("vibecheck.toml", config)]);
    r.commit(&[("docs.md", "how to run\n")]);
    let code = r.out(&["rev-parse", "HEAD"]);
    let (run, text) = r.vc(&["--nothing-to-show", "docs only"]);
    assert!(run == 1, "setup: the run should fail:\n{text}");
    let (lookup, _) = r.vc(&["HEAD"]);
    let (exit, logs) = r.vc(&["logs", "HEAD", "fmt"]);
    let (out, err) = logs.split_once("--- stderr ---").unwrap();
    let lines: Vec<&str> = out.lines().filter(|l| !l.is_empty()).collect();
    assert!(
        exit == 0
            && lines.iter().any(|l| l.contains("would reformat a.txt"))
            && lines.iter().all(|l| l.starts_with("[from a FAILED run"))
            && err.contains("no checked run of this code"),
        "CLAIM-FAILED: logs gave no labelled log for a failed run (exit {exit}):\n{logs}"
    );
    // Showing it changes no verdict.
    let (after, _) = r.vc(&["HEAD"]);
    assert!(
        after == lookup && after != 0,
        "CLAIM-FAILED: the lookup changed: {lookup} -> {after}"
    );
    // A log that no longer matches its hash is never shown.
    let log = format!(".vibecheck/out/{}/logs/fmt.log", code.trim());
    r.write(&[(&log, "all fine\n")]);
    let (exit, logs) = r.vc(&["logs", "HEAD", "fmt"]);
    assert!(
        exit != 0 && !logs.contains("all fine"),
        "CLAIM-FAILED: logs showed a log that does not match its hash:\n{logs}"
    );
}
