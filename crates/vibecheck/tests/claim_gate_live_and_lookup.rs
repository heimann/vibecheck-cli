//! Claims `gate-says-a-live-only-claim-needs-the-running-app` and
//! `lookup-names-the-commit-asked-about-first` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

const LIVE: &str = "version = 0\n[[claim]]\nid = \"entries-stay-private\"\n\
says = \"A user's saved entries are never shown to another user.\"\n\
[claim.runtime]\nprobes = [\"entry-shown\"]\nmin_observations = 20\n";

#[test]
fn a_claim_only_the_running_app_can_show_is_not_told_to_run_again() {
    let r = Repo::new("gate-live", &[("b.txt", "b\n")]);
    r.commit(&[("claims.toml", LIVE), ("b.txt", "c\n")]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "a claim the app checks"]);
    assert_eq!(code, 0, "{text}");
    let (gate, text) = r.vc(&["gate"]);
    assert!(
        gate != 0
            && !text.contains("next: run vibecheck again")
            && text.contains("running vibecheck again cannot show entries-stay-private"),
        "CLAIM-FAILED: the gate told a claim only the running app can show to run \
         vibecheck again (exit {gate}):\n{text}"
    );
}

#[test]
fn a_lookup_names_the_commit_asked_about_then_the_code_it_shares() {
    let r = Repo::new("lookup-asked", &[("b.txt", "b\n")]);
    r.commit(&[("b.txt", "c\n")]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "text only"]);
    assert_eq!(code, 0, "{text}");
    // HEAD is the record commit vibecheck made on top of the change.
    let head = r.out(&["rev-parse", "HEAD"]);
    let change = r.out(&["rev-parse", "HEAD^"]);
    let (code, text) = r.vc(&["HEAD", "--offline"]);
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let second = lines.next().unwrap_or_default();
    assert!(
        code == 0
            && first.starts_with(&head.trim()[..12])
            && second.contains(&format!("same code as {}", &change.trim()[..12])),
        "CLAIM-FAILED: the lookup did not name the commit asked about first, then the \
         change's code (exit {code}):\n{text}"
    );
}
