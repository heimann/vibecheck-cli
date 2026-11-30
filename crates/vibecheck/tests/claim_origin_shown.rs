//! Claim `strengthened-test-shown-on-the-original-code` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};

/// The link test, stronger: the link must go to collection 1.
const STRONGER: &str =
    "grep -q 'href=\"/c/1\"' row.html || { echo 'AssertionError: no link to /c/1'; exit 1; }\n";
/// Edited, but no stronger against the code before the link existed: it
/// passes there too.
const WEAKER: &str = "grep -q Reading row.html || { echo 'AssertionError: no name'; exit 1; }\n";

/// names-link, requiring shown, added and merged, now on branch `next`.
fn merged(name: &str) -> Repo {
    let r = Repo::new(name, &[("row.html", "<span>Reading</span>\n")]);
    let claim = link_claim("sh tests/link.sh").replace(
        "[claim.test]",
        "depends_on = [\"row.html\"]\nrequired_strength = \"shown\"\n[claim.test]",
    );
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &claim),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "feature"]);
    r.git(&["checkout", "-qb", "next"]);
    r
}

fn state(r: &Repo) -> String {
    let (_, text) = r.vc(&["claims", "--json"]);
    let v: serde_json::Value =
        serde_json::from_str(text.lines().next().unwrap_or_default()).unwrap_or_default();
    v["claims"][0]["state"]
        .as_str()
        .unwrap_or("none")
        .to_string()
}

#[test]
fn a_test_only_change_that_strengthens_a_test_shows_it_on_the_original_code() {
    let r = merged("origin-shown");
    r.commit(&[("tests/link.sh", STRONGER)]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code == 0 && text.contains("SHOWN AGAIN") && text.contains("before the behavior"),
        "CLAIM-FAILED: a stronger test that fails on the code before the link was not shown: {code}\n{text}"
    );
    let now = state(&r);
    assert!(
        now == "holds",
        "CLAIM-FAILED: the claim requiring shown does not hold after the stronger test was shown: {now}"
    );
}

#[test]
fn an_edited_test_that_passes_on_the_original_code_shows_nothing() {
    let r = merged("origin-weak");
    r.commit(&[("tests/link.sh", WEAKER)]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "test reworded"]);
    assert!(
        code == 0 && !text.contains("SHOWN AGAIN"),
        "CLAIM-FAILED: an edited test that passes on the original code was counted as shown: {code}\n{text}"
    );
    let now = state(&r);
    assert!(
        now == "weak",
        "CLAIM-FAILED: a claim requiring shown holds on a test nobody showed: {now}"
    );
}
