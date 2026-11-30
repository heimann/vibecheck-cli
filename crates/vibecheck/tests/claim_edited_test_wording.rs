//! Claim `refused-edited-test-names-the-real-reason` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};

/// The edited test checks for a button, which the old code lacks, so it
/// fails there the way the claim says; the old test checks for a link,
/// which the new code dropped, so it fails on the new code.
const BUTTON_TEST: &str =
    "grep -q button row.html || { echo 'AssertionError: no button in row'; exit 1; }\n";

#[test]
fn a_refused_edited_test_says_why_when_it_did_fail_on_the_old_code() {
    let r = Repo::new(
        "edited-wording",
        &[
            ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
            ("claims.toml", &link_claim("sh tests/link.sh")),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    r.commit(&[
        ("row.html", "<button data-c=\"1\">Reading</button>\n"),
        ("tests/link.sh", BUTTON_TEST),
    ]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert!(
        code == 1 && text.contains("[X] BROKEN (old test fails now)  claim names-link"),
        "the old test failing on the new code must still refuse the change (exit {code}):\n{text}"
    );
    assert!(
        text.contains("edited test on the base  failed, as it should: AssertionError: no button")
            && text.contains("but its old test fails on the new code, so it is not shown again"),
        "CLAIM-FAILED: the refusal does not say the edited test failed as it should and why the \
         claim is refused:\n{text}"
    );
    assert!(
        !text.contains("without failing the way"),
        "CLAIM-FAILED: it says the edited test did not fail the right way, though it did:\n{text}"
    );
}
