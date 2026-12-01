//! Claim `plain-vibecheck-attacks-promises-and-prints-a-card` (claims.toml).
//! Kept in its own file so vibecheck can copy it onto the old code and see
//! it fail there.
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

const CLAIMS: &str = r#"version = 0
[[claim]]
id = "big-orders-discounted"
says = "Orders of 100 or more get 10 off."
depends_on = ["price.py"]
[claim.test]
run = "python3 -B -m unittest -q test_big"
files = ["test_big.py"]
fails_with = "AssertionError"
"#;

/// Checks 150 and 100 but never 99, so a break of the boundary slips past.
const TEST: &str = "import unittest\nfrom price import discount\n\n\
class T(unittest.TestCase):\n    def test_big(self):\n        \
self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(100), 90)\n";

#[test]
fn a_passing_run_attacks_its_new_promise_and_the_card_shows_only_what_ran() {
    let r = Repo::new(
        "change-card",
        &[
            (".gitignore", ".vibecheck/\n__pycache__/\n"),
            ("price.py", "def discount(total):\n    return total\n"),
            ("claims.toml", "version = 0\n"),
        ],
    );
    r.commit(&[
        (
            "price.py",
            "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n",
        ),
        ("test_big.py", TEST),
        ("claims.toml", CLAIMS),
    ]);
    let (code, run) = r.vc(&["--base", "main"]);
    let stdout = run.split("--- stderr ---").next().unwrap_or_default();
    let card = stdout.split("vibecheck card:").nth(1).unwrap_or_default();
    // Real break-it results, read back from the committed review record;
    // kinds of evidence with no record say so instead of making one up.
    assert!(
        code == 0
            && stdout.contains("break-it: attacked this change's promises in")
            && card.contains("big-orders-discounted: Orders of 100 or more get 10 off.")
            && card.contains("failed on the old code, as it should")
            && card.contains("break-it     the test caught")
            && card.contains("slipped past:")
            && card.contains("old vs new   not run on this code")
            && card.contains("reader       no second reader yet")
            && card.contains("now          BROKEN")
            && card.contains("promise is BROKEN")
            && card.contains("Not shown by anything here:"),
        "CLAIM-FAILED: plain vibecheck (exit {code}) printed:\n{run}"
    );
    // The card on its own reads the same records, and fails while a
    // promise of the change is broken.
    let (code, again) = r.vc(&["card"]);
    assert!(
        code == 1 && again.contains("break-it     the test caught"),
        "CLAIM-FAILED: vibecheck card (exit {code}) printed:\n{again}"
    );
    // Since when the promise has been shown, from its record's own date.
    let (_, listed) = r.vc(&["claims"]);
    assert!(
        listed.contains("first shown 20") && listed.contains(", as worded now"),
        "CLAIM-FAILED: vibecheck claims did not say since when:\n{listed}"
    );
    // Attacked once per code: running again reuses the review.
    let (_, rerun) = r.vc(&[]);
    assert!(
        !rerun.contains("break-it: attacked"),
        "CLAIM-FAILED: plain vibecheck on the same code attacked it again:\n{rerun}"
    );
}
