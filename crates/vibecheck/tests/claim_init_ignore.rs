//! Claim `init-adds-the-ignore-line-once` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

#[test]
fn init_leaves_gitignore_alone_when_committed_proofs_exist() {
    let r = Repo::new("init-ignore", &[("row.html", "x\n")]);
    // Proofs committed under .vibecheck/, as verify does, then init again.
    r.write(&[(".vibecheck/out/x/attestation.json", "{}\n")]);
    r.git(&["add", "-f", ".vibecheck/out/x/attestation.json"]);
    r.git(&["commit", "-qm", "proof"]);
    let (code, text) = r.vc(&["init"]);
    let ignore = r.read(".gitignore");
    assert!(
        code == 0 && ignore.matches(".vibecheck/").count() == 1,
        "CLAIM-FAILED: init added a second .vibecheck/ line (exit {code}):\n{ignore}\n{text}"
    );
}
