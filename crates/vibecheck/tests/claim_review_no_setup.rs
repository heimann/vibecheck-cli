//! Claim `review-skips-setup-when-there-is-nothing-to-review` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

/// Setup that would fail, so a review that runs it cannot say anything else.
const CONFIG: &str = "version = 0\n[env]\npass = [\"PATH\"]\n[[setup]]\nrun = \"exit 3\"\n\
[[check]]\nid = \"ok\"\nkind = \"test\"\nrun = \"echo ok\"\nrequired = true\n";

#[test]
fn a_review_with_no_claim_to_break_runs_no_setup() {
    let r = Repo::new("review-no-setup", &[("vibecheck.toml", CONFIG)]);
    r.commit(&[("app.py", "def f(x):\n    return x + 1\n")]);
    let (code, text) = r.vc(&["review", "--session", "reviewer", "--base", "main"]);
    assert!(
        code == 0 && text.contains("nothing to review") && !text.contains("setup:"),
        "CLAIM-FAILED: a review with no claim to break ran setup first (exit {code}):\n{text}"
    );
}
