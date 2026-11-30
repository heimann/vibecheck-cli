//! Claim `numstat-counts-never-overflow` (claims.toml). Kept in its own file
//! so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use vibecheck_core::change::parse_numstat;

#[test]
fn counts_too_large_to_add_are_an_error_not_a_crash() {
    let max = u64::MAX;
    let out = format!("{max}\t0\ta.rs\x001\t0\tb.rs\x00");
    // A crash (an overflow panic) is what the claim rules out, so catch it.
    let result = std::panic::catch_unwind(|| parse_numstat(out.as_bytes()));
    assert!(
        matches!(result, Ok(Err(_))),
        "CLAIM-FAILED: summing numstat counts past u64::MAX must return an error, got {result:?}"
    );
    let one = format!("{max}\t0\ta.rs\x00");
    assert_eq!(parse_numstat(one.as_bytes()).unwrap().insertions, max);
}
