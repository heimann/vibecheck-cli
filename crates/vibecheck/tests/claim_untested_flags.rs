//! Claim `untested-claim-changes-are-flagged` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

const BASE: &str = "version = 0\n[[claim]]\nid = \"stays-private\"\n\
    says = \"Entries stay private.\"\n";

#[test]
fn changing_or_adding_a_claim_with_no_test_is_flagged() {
    let r = Repo::new("untested", &[("claims.toml", BASE)]);
    let changed = format!(
        "{BASE}[claim.runtime]\nprobes = [\"privacy\"]\nmin_observations = 10\n\
         [[claim]]\nid = \"links-once\"\nsays = \"Sign-in links work once.\"\n"
    );
    r.commit(&[("claims.toml", &changed)]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert!(
        code == 0
            && text
                .contains("[!] FLAG: claim stays-private (no test): its runtime settings changed")
            && text.contains("[!] FLAG: claim links-once (no test): added with no test"),
        "CLAIM-FAILED: a change to a claim with no test was not flagged (exit {code}):\n{text}"
    );
}
