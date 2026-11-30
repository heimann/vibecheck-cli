//! Claim `touched-claims-hold-for-old-cases-only` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{Repo, LINK_TEST};

const CLAIM: &str = "version = 0\n[[claim]]\nid = \"names-link\"\n\
    says = \"Each collection name links to its collection.\"\ndepends_on = [\"row.html\"]\n\
    [claim.test]\nrun = \"sh tests/link.sh\"\nfiles = [\"tests/link.sh\"]\nfails_with = \"AssertionError\"\n";

#[test]
fn a_kept_claim_whose_code_changed_holds_only_for_its_old_cases() {
    let r = Repo::new(
        "touched",
        &[
            ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
            ("claims.toml", CLAIM),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    // A new row without a link, which the claim's test never looks at.
    r.commit(&[(
        "row.html",
        "<a href=\"/c/1\">Reading</a>\n<span>Cooking</span>\n",
    )]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert_eq!(code, 0, "CLAIM-FAILED: {text}");
    assert!(
        text.contains("[!] HOLDS FOR OLD CASES ONLY  CHECKED / SELF-SIGNED claim names-link")
            && text.contains("touched code it depends on: row.html;")
            && text.contains(
                "that new code this change added to what a claim depends on keeps it: names-link"
            ),
        "CLAIM-FAILED: a claim read as holding for code its test may not cover:\n{text}"
    );

    // A change outside what it depends on leaves it plainly holding.
    r.git(&["reset", "-q", "--hard", "main"]);
    r.commit(&[("notes.md", "notes\n")]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert!(
        code == 0 && text.contains("[+] HOLDS  CHECKED / SELF-SIGNED claim names-link"),
        "CLAIM-FAILED: {text}"
    );
}
