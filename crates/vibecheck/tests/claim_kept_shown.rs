//! Claim `edited-test-shows-a-kept-claim-again` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};

/// The link test, extended: the link must also carry a title.
const TITLE_TEST: &str =
    "grep -q href row.html || { echo 'AssertionError: no link in row'; exit 1; }\n\
grep -q title= row.html || { echo 'AssertionError: no title on link'; exit 1; }\n";

/// A repo where claim names-link was added and merged, now on branch `next`.
fn merged(name: &str) -> Repo {
    let r = Repo::new(name, &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "feature"]);
    r.git(&["checkout", "-qb", "next"]);
    r
}

fn gate_state(r: &Repo) -> (i32, String) {
    let (code, text) = r.vc(&["gate", "--json"]);
    let v: serde_json::Value =
        serde_json::from_str(text.lines().next().unwrap_or_default()).unwrap_or_default();
    (
        code,
        v["claims"][0]["state"]
            .as_str()
            .unwrap_or("none")
            .to_string(),
    )
}

#[test]
fn an_edited_test_that_fails_on_the_old_code_shows_a_kept_claim_again() {
    // The change touches the row and extends the claim's test to cover it.
    let r = merged("kept-shown");
    r.commit(&[
        (
            "row.html",
            "<a href=\"/c/1\" title=\"Reading\">Reading</a>\n",
        ),
        ("tests/link.sh", TITLE_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code == 0 && text.contains("change shown") && !text.contains("OLD CASES ONLY"),
        "CLAIM-FAILED: an extended test that fails on the old code did not show the change: {code}\n{text}"
    );
    let (code, state) = gate_state(&r);
    assert!(
        code == 0 && state == "holds",
        "CLAIM-FAILED: the gate did not count the extended test: {code} {state}"
    );

    // Control: an edit to the test that still passes on the old code shows
    // nothing, so the claim stays flagged and the gate is not ready.
    let r = merged("kept-not-shown");
    r.commit(&[
        ("row.html", "<a href=\"/c/2\">Reading</a>\n"),
        ("tests/link.sh", &format!("# reworded\n{LINK_TEST}")),
    ]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "moved the link"]);
    assert!(
        code == 0 && text.contains("OLD CASES ONLY"),
        "CLAIM-FAILED: a test edit that shows nothing cleared the flag: {code}\n{text}"
    );
    let (code, state) = gate_state(&r);
    assert!(
        code == 1 && state == "old_cases_only",
        "CLAIM-FAILED: the gate counted a test edit that shows nothing: {code} {state}"
    );
}
