//! Claim `claims-lists-and-gate-decides` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

#[test]
fn claims_lists_while_gate_decides_with_a_short_id() {
    let r = Repo::new("claims-vs-gate", &[("claims.toml", "version = 0\n")]);
    let head = r.out(&["rev-parse", "HEAD"]);
    let (code, claims) = r.vc(&["claims"]);
    assert!(
        code == 0 && claims.starts_with("No claims yet.") && !claims.contains("READY"),
        "CLAIM-FAILED: vibecheck claims (exit {code}) printed:\n{claims}"
    );
    let (code, gate) = r.vc(&["gate"]);
    assert!(
        code == 1
            && gate.starts_with(&format!("NOT READY at {}\n", &head.trim()[..12]))
            && gate.contains("claims.toml has no claims yet")
            && gate.contains("last run of this code: NOT RUN"),
        "CLAIM-FAILED: vibecheck gate (exit {code}) printed:\n{gate}"
    );
}
