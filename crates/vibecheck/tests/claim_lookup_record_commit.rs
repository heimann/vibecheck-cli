//! Claim `lookup-on-vibecheck-own-commit-names-the-change` (claims.toml).
//! Kept in its own file so vibecheck can copy it onto the old code and see
//! it fail there.
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

#[test]
fn a_lookup_of_vibechecks_own_commit_does_not_lead_with_its_message() {
    let r = Repo::new("lookup-record-commit", &[("a.txt", "x\n")]);
    r.commit(&[("docs.md", "how to run\n")]);
    let change = r.out(&["rev-parse", "HEAD"]);
    let (code, _) = r.vc(&["--nothing-to-show", "docs only"]);
    assert_eq!(code, 0);
    let tip = r.out(&["rev-parse", "HEAD"]);
    assert_ne!(tip.trim(), change.trim(), "verify committed no proof");
    let (code, text) = r.vc(&[tip.trim()]);
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let second = lines.next().unwrap_or_default();
    assert!(
        code == 0
            && first.starts_with(&tip.trim()[..12])
            && first.contains("vibecheck's own commit")
            && !first.contains("vibecheck: pass for")
            && second.contains(&format!("same code as {}", &change.trim()[..12]))
            && second.contains("by t,"),
        "CLAIM-FAILED: the lookup of vibecheck's own commit (exit {code}) printed:\n{text}"
    );
}
