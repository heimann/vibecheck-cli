//! Claim `runs-that-differ-only-in-the-claim-rule-are-not-flaky` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

#[test]
fn a_claim_rule_failure_then_a_reason_is_not_called_flaky() {
    // claims.toml exists, so a change with no claim and no reason fails.
    let r = Repo::new("disagree-rule", &[("claims.toml", "version = 0\n")]);
    r.commit(&[("docs.md", "how to run\n")]);
    let (first, text) = r.vc(&[]);
    assert!(
        first == 1,
        "setup: the first run should fail the claim rule:\n{text}"
    );
    let (second, text) = r.vc(&["--nothing-to-show", "docs only"]);
    assert!(
        second == 0,
        "setup: the run with a reason should pass:\n{text}"
    );
    let (_, explain) = r.vc(&["explain", "HEAD"]);
    let (_, lookup) = r.vc(&["HEAD"]);
    for out in [&explain, &lookup] {
        assert!(
            !out.contains("flaky") && out.contains("differ only in the claim rule")
                && out.contains("\"docs only\""),
            "CLAIM-FAILED: runs that differ only in the claim rule were not told apart from a flaky check:\n{out}"
        );
    }
}

#[test]
fn a_check_that_failed_then_passed_is_still_called_flaky() {
    let marker = std::env::temp_dir().join(format!("vibecheck-flaky-{}", std::process::id()));
    std::fs::write(&marker, "x").unwrap();
    let config = format!(
        "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"wobbly\"\n\
         kind = \"test\"\nrun = \"test ! -f {}\"\nrequired = true\n",
        marker.display()
    );
    let r = Repo::new("disagree-check", &[("vibecheck.toml", &config)]);
    r.commit(&[("docs.md", "how to run\n")]);
    let (first, text) = r.vc(&["--nothing-to-show", "docs only"]);
    assert!(
        first == 1,
        "setup: the check should fail while the marker exists:\n{text}"
    );
    std::fs::remove_file(&marker).unwrap();
    let (second, text) = r.vc(&["--nothing-to-show", "docs only"]);
    assert!(second == 0, "setup: the check should pass now:\n{text}");
    let (_, explain) = r.vc(&["explain", "HEAD"]);
    assert!(
        explain.contains("flaky") && explain.contains("wobbly"),
        "CLAIM-FAILED: a check that failed and then passed on the same code was not called possibly flaky:\n{explain}"
    );
}
