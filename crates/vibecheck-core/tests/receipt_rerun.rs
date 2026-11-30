//! Claim `receipt-re-ran-means-agreed` (claims.toml). Kept in its own file
//! so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use vibecheck_core::keys::parse_trusted_keys;
use vibecheck_core::receipt::check;

const KEY: &str = include_str!("../testdata/receipt/ledger_key.pub");
const AGREES_DOC: &[u8] = include_bytes!("../testdata/receipt/rerun-agrees.json");
const AGREES: &[u8] = include_bytes!("../testdata/receipt/rerun-agrees.receipt.json");
const FORGED_DOC: &[u8] = include_bytes!("../testdata/receipt/rerun-forged.json");
const FORGED: &[u8] = include_bytes!("../testdata/receipt/rerun-forged.receipt.json");

#[test]
fn a_receipt_says_re_ran_only_for_a_rerun_that_agreed() {
    let pinned = parse_trusted_keys(KEY).unwrap();
    let agrees = check(AGREES, AGREES_DOC, &pinned);
    assert!(
        agrees.as_ref().is_ok_and(|r| r.re_ran()),
        "CLAIM-FAILED: the ledger's receipt for a re-run that agreed must check out and say re_ran, got {agrees:?}"
    );
    let forged = check(FORGED, FORGED_DOC, &pinned);
    assert!(
        forged.as_ref().is_ok_and(|r| !r.re_ran()),
        "CLAIM-FAILED: the receipt for a forged bundle the ledger could not reproduce must check out without re_ran, got {forged:?}"
    );
}
