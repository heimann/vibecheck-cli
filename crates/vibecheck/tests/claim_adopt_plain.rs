//! Claim `adopt-summary-is-plain` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

const WORKFLOW: &str = concat!(
    "name: CI\n",
    "on: [push]\n",
    "jobs:\n",
    "  test:\n",
    "    runs-on: ubuntu-latest\n",
    "    services:\n",
    "      postgres:\n",
    "        image: postgres:16\n",
    "    steps:\n",
    "      - uses: actions/checkout@v4\n",
    "      - run: ./test.sh\n",
);

#[test]
fn adopt_says_each_thing_once_in_plain_words() {
    let r = Repo::new("adopt-plain", &[(".github/workflows/ci.yml", WORKFLOW)]);
    // adopt writes vibecheck.toml only where there is none yet.
    r.git(&["rm", "-q", "vibecheck.toml"]);
    r.git(&["commit", "-qm", "no vibecheck yet"]);
    let (code, text) = r.vc(&["adopt"]);
    let config = r.read("vibecheck.toml");
    assert!(
        code == 0
            && text.matches("postgres").count() == 1
            && !text.contains("Side by side")
            && !text.contains("results not read")
            && !text.contains("not proven")
            && !text.contains("(commit it)")
            && !text.contains("signed with key")
            && !config.contains("stops counting"),
        "CLAIM-FAILED: adopt (exit {code}) printed:\n{text}\n--- vibecheck.toml ---\n{config}"
    );
}
