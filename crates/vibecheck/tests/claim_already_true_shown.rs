//! Claim `already-true-claim-shown-by-its-edited-test` (claims.toml). Kept
//! in its own file so vibecheck can copy it onto the old code and see it
//! fail there.
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

const CLAIMS: &str = "version = 0\n[[claim]]\nid = \"email-hides-values\"\n\
     says = \"The failed-job email lists argument names, never their values.\"\n\
     depends_on = [\"email.txt\", \"tests/email.sh\"]\n\
     [claim.test]\nrun = \"sh tests/email.sh\"\nfiles = [\"tests/email.sh\"]\n\
     already_true = true\nfails_with = \"AssertionError\"\n";

const OLD_TEST: &str =
    "grep -q private email.txt && { echo 'AssertionError: value shown'; exit 1; }; exit 0\n";
/// Also checks the new case: argument names are sorted.
const NEW_TEST: &str = "grep -q private email.txt && { echo 'AssertionError: value shown'; exit 1; }\n\
     grep -q 'Arg keys: body, id' email.txt || { echo 'AssertionError: keys not sorted'; exit 1; }\n";

#[test]
fn an_already_true_claims_edited_test_that_fails_on_the_old_code_shows_it() {
    let r = Repo::new(
        "already-true-shown",
        &[("email.txt", "Arg keys: id, body\n")],
    );
    r.commit(&[("claims.toml", CLAIMS), ("tests/email.sh", OLD_TEST)]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "adds an already-true claim"]);
    assert_eq!(
        code, 0,
        "CLAIM-FAILED: an already_true claim with fails_with was refused: {text}"
    );
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "feature"]);
    r.git(&["checkout", "-qb", "next"]);
    r.commit(&[
        ("email.txt", "Arg keys: body, id\n"),
        ("tests/email.sh", NEW_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code == 0 && text.contains("SHOWN AGAIN") && !text.contains("old cases only"),
        "CLAIM-FAILED: an edited already_true test that fails on the old code did not show the claim: {code}\n{text}"
    );
}

#[test]
fn an_already_true_claims_edited_test_that_passes_on_the_old_code_shows_nothing() {
    let r = Repo::new(
        "already-true-weak",
        &[("email.txt", "Arg keys: id, body\n")],
    );
    r.commit(&[("claims.toml", CLAIMS), ("tests/email.sh", OLD_TEST)]);
    let (code, _) = r.vc(&["verify", "--nothing-to-show", "adds an already-true claim"]);
    assert_eq!(code, 0, "CLAIM-FAILED: setup verify failed");
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "feature"]);
    r.git(&["checkout", "-qb", "next"]);
    r.commit(&[
        ("email.txt", "Arg keys: body, id\n"),
        ("tests/email.sh", format!("# reworded\n{OLD_TEST}").as_str()),
    ]);
    let (_, text) = r.vc(&["verify", "--nothing-to-show", "reworded test"]);
    assert!(
        !text.contains("SHOWN AGAIN"),
        "CLAIM-FAILED: an edited already_true test that passes on the old code counted as shown:\n{text}"
    );
}
