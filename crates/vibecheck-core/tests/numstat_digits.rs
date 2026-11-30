//! Claim `numstat-counts-are-digits` (claims.toml). Kept in its own file so
//! vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use vibecheck_core::change::parse_numstat;

#[test]
fn a_count_is_plain_digits_or_a_dash() {
    for bad in ["+3", " 3", "3 ", "", "0x3", "-3", "٣"] {
        let out = format!("{bad}\t0\ta.rs\x00");
        assert!(
            parse_numstat(out.as_bytes()).is_err(),
            "CLAIM-FAILED: numstat count {bad:?} was accepted"
        );
    }
    assert_eq!(parse_numstat(b"3\t-\ta.rs\x00").unwrap().insertions, 3);
    assert_eq!(parse_numstat(b"-\t-\ta.png\x00").unwrap().insertions, 0);
}
