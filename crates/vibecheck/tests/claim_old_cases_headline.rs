//! Claim `old-cases-only-is-never-shown-as-proof` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{Repo, LINK_TEST};

const CLAIM: &str = "version = 0\n[[claim]]\nid = \"names-link\"\n\
    says = \"Each collection name links to its collection.\"\ndepends_on = [\"row.html\"]\n\
    [claim.test]\nrun = \"sh tests/link.sh\"\nfiles = [\"tests/link.sh\"]\nfails_with = \"AssertionError\"\n";

#[test]
fn a_claim_holding_for_old_cases_only_never_reads_as_proof() {
    let r = Repo::new(
        "old-cases",
        &[
            ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
            ("claims.toml", CLAIM),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    r.commit(&[(
        "row.html",
        "<a href=\"/c/1\">Reading</a>\n<span>Cooking</span>\n",
    )]);
    let (code, run) = r.vc(&["verify", "--nothing-to-show", "x"]);
    let headline = run
        .lines()
        .find(|l| l.starts_with("vibecheck: PASS"))
        .unwrap_or("");
    assert!(
        code == 0
            && !headline.contains("nothing else broke")
            && headline.contains("1 claim holds only for its old cases")
            && headline.contains("names-link"),
        "CLAIM-FAILED: the run's headline read as clean with a claim holding for old cases only:\n{run}"
    );
    let (_, lookup) = r.vc(&["HEAD"]);
    assert!(
        lookup.contains("[!] NOT PROVEN FOR THIS CHANGE: 1 claim holds only for its old cases"),
        "CLAIM-FAILED: the commit lookup did not say the claim is not proven for the change:\n{lookup}"
    );
    let (_, json) = r.vc(&["HEAD", "--json"]);
    assert!(
        json.contains("\"old_cases_only\":[\"names-link\"]"),
        "CLAIM-FAILED: the lookup's JSON did not list the claim as old_cases_only:\n{json}"
    );
    let (_, explain) = r.vc(&["explain", "HEAD", "--claim", "names-link", "--json"]);
    assert!(
        explain.contains("\"old_cases_only\""),
        "CLAIM-FAILED: explain did not give the claim the state old_cases_only:\n{explain}"
    );
}
