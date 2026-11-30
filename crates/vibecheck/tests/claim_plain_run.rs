//! Claim `run-and-lookup-read-plainly` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

#[test]
fn a_run_and_its_lookup_say_passed_with_short_ids_and_name_the_users_change() {
    let r = Repo::new("plain-run", &[("a.txt", "x\n")]);
    r.commit(&[("docs.md", "how to run\n")]);
    let head = r.out(&["rev-parse", "HEAD"]);
    let head = head.trim();
    let (code, run) = r.vc(&["--nothing-to-show", "docs only"]);
    let stdout = run.split("--- stderr ---").next().unwrap_or_default();
    assert!(
        code == 0
            && stdout.starts_with("vibecheck: PASSED, no claims.toml yet")
            && !stdout.contains("nothing about the change itself")
            && stdout.contains("no new claim: docs only")
            && !stdout.contains(head)
            && !stdout.contains("attestation.json")
            && !stdout.contains("self-reported")
            && !run.contains("proof committed"),
        "CLAIM-FAILED: the run (exit {code}) printed:\n{run}"
    );
    let (code, look) = r.vc(&[]);
    assert!(
        code == 0
            && look.contains("[+] PASSED")
            && look
                .lines()
                .next()
                .is_some_and(|l| l.starts_with(&head[..12]))
            && look.contains("Already passed")
            && !look.contains("PROVEN HERE")
            && !look.contains("no session given")
            && !look.contains("found in:")
            && !look.contains("same code as"),
        "CLAIM-FAILED: plain vibecheck on a passed change (exit {code}) printed:\n{look}"
    );
}

#[test]
fn show_markdown_on_a_commit_prints_the_markdown_block() {
    let r = Repo::new("plain-markdown", &[("a.txt", "x\n")]);
    r.commit(&[("docs.md", "how to run\n")]);
    let (code, _) = r.vc(&["--nothing-to-show", "docs only"]);
    assert_eq!(code, 0);
    let (code, md) = r.vc(&["show", "HEAD", "--markdown"]);
    assert!(
        code == 0 && md.starts_with("### vibecheck: PASSED") && md.contains("| Check |"),
        "CLAIM-FAILED: show HEAD --markdown (exit {code}) printed:\n{md}"
    );
}
