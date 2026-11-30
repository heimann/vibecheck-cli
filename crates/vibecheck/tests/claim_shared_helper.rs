//! Claim `shared-test-helpers-can-change` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

const CLAIM: &str = "version = 0\n[[claim]]\nid = \"names-link\"\n\
    says = \"Each collection name links to its collection.\"\n\
    [claim.test]\nrun = \"sh tests/link.sh\"\nfiles = [\"tests/link.sh\", \"tests/helper.sh\"]\n\
    fails_with = \"AssertionError\"\n";

const LINK: &str = ". tests/helper.sh\ngrep -q href row.html || fail 'no link in row'\n";

#[test]
fn a_new_claim_may_edit_a_test_helper_the_old_code_already_has() {
    let r = Repo::new(
        "shared-helper",
        &[
            ("row.html", "<span>Reading</span>\n"),
            ("tests/helper.sh", "fail() { echo \"$1\"; exit 1; }\n"),
        ],
    );
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", CLAIM),
        ("tests/link.sh", LINK),
        (
            "tests/helper.sh",
            "fail() { echo \"AssertionError: $1\"; exit 1; }\n",
        ),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code == 0 && text.contains("change shown"),
        "CLAIM-FAILED: editing a helper the old code has stopped the claim being shown (exit {code}):\n{text}"
    );

    // A test that edits its copied helper on the old code still changed the base copy.
    r.git(&["reset", "-q", "--hard", "main"]);
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", CLAIM),
        (
            "tests/link.sh",
            &format!("echo x >> tests/helper.sh\n{LINK}"),
        ),
        (
            "tests/helper.sh",
            "fail() { echo \"AssertionError: $1\"; exit 1; }\n",
        ),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code == 1 && text.contains("the base copy changed while it ran"),
        "CLAIM-FAILED: a test that edited its copied helper on the old code still counted (exit {code}):\n{text}"
    );
}
