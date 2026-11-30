//! Claim `claims-take-runtime-review-compare-proof-tables` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{Repo, LINK_TEST};

const CLAIM: &str = "version = 0\n[[claim]]\nid = \"names-link\"\n\
    says = \"Each collection name links to its collection.\"\n\
    [claim.test]\nrun = \"sh tests/link.sh\"\nfiles = [\"tests/link.sh\"]\nfails_with = \"AssertionError\"\n\
    [claim.runtime]\nprobes = [\"row-links\"]\nmin_observations = 50\n\
    [claim.review]\nmutate = [\"row.html\"]\n\
    [claim.compare]\ndeclared = [\"markup\"]\n";

#[test]
fn verify_reads_claims_with_the_optional_tables() {
    let r = Repo::new("tables", &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", CLAIM),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code == 0 && text.contains("change shown"),
        "CLAIM-FAILED: a claim with runtime, review and compare tables did not verify (exit {code}):\n{text}"
    );
}
