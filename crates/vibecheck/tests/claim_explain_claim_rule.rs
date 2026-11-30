//! Claim `explain-names-a-claim-rule-failure` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

#[test]
fn explain_gives_the_claim_rule_reason_word_for_word() {
    let r = Repo::new("explain-rule", &[("claims.toml", "version = 0\n")]);
    r.commit(&[("docs.md", "how to run\n")]);
    let (code, run) = r.vc(&[]);
    let line = "no new claim and no reason: add a claim, or pass --nothing-to-show \"<why>\"";
    assert!(
        code == 1 && run.contains(line),
        "setup: the run should fail the claim rule:\n{run}"
    );
    let (code, explain) = r.vc(&["explain", "HEAD"]);
    assert!(
        code == 1 && explain.contains(line) && !explain.contains("Nothing failed"),
        "CLAIM-FAILED: explain did not give the reason the run failed (exit {code}):\n{explain}"
    );
}
