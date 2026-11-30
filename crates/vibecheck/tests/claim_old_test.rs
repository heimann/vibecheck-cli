//! Claim `weakened-test-cannot-hide-a-break` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};

#[test]
fn editing_a_kept_claims_test_also_runs_its_old_test_on_the_new_code() {
    let claim = link_claim("sh tests/link.sh");
    let r = Repo::new(
        "old-test",
        &[
            ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
            ("claims.toml", &claim),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    // The change breaks the claim and weakens its test until it passes.
    r.commit(&[
        ("row.html", "<span>Reading</span>\n"),
        ("tests/link.sh", "true\n"),
    ]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert!(
        code == 1 && text.contains("[X] BROKEN (old test fails now)  claim names-link"),
        "CLAIM-FAILED: a weakened test hid a broken claim (exit {code}):\n{text}"
    );

    // Editing the test without breaking the claim still passes.
    r.git(&["reset", "-q", "--hard", "main"]);
    r.commit(&[("tests/link.sh", &format!("# clearer message\n{LINK_TEST}"))]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert_eq!(
        code, 0,
        "CLAIM-FAILED: an edited test that still holds failed:\n{text}"
    );
    assert!(text.contains("[+] HOLDS"), "CLAIM-FAILED:\n{text}");
}
