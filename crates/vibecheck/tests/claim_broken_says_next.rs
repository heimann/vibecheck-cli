//! Claim `a-broken-claim-says-what-to-do` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};

#[test]
fn a_claim_broken_by_a_weakened_test_says_what_to_do_next() {
    let claim = link_claim("sh tests/link.sh");
    let r = Repo::new(
        "broken-next",
        &[
            ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
            ("claims.toml", &claim),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    r.commit(&[
        ("row.html", "<span>Reading</span>\n"),
        ("tests/link.sh", "true\n"),
    ]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert!(
        code == 1
            && text.contains("vibecheck: FAILED")
            && text.contains("next: the test from before this change fails on it")
            && !text.contains("its test passing shows only the cases it already had"),
        "CLAIM-FAILED: a broken claim did not say what to do (exit {code}):\n{text}"
    );
}
