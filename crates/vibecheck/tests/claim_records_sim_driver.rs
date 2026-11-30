//! Claim `records-survive-a-simulation-claim-without-a-report` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{Repo, LINK_TEST};
use serde_json::Value;

/// Ids of the claims with a record committed at HEAD.
fn recorded(r: &Repo) -> Vec<String> {
    let listing = r.out(&[
        "ls-tree",
        "-r",
        "--name-only",
        "HEAD",
        ".vibecheck/evidence",
    ]);
    let mut ids: Vec<String> = listing
        .lines()
        .filter(|p| p.ends_with("/record.json"))
        .map(|p| {
            let v: Value = serde_json::from_slice(&r.show(p)).unwrap();
            v["claim"]["id"].as_str().unwrap_or("").to_string()
        })
        .collect();
    ids.sort();
    ids
}

// Like the payments sample's random-traffic claim: a "simulation" whose
// script ends with an input count but prints no simulation report.
const SIM_TEST: &str = "grep -q href row.html || { echo 'AssertionError: no link'; exit 1; }\n\
                        echo 'vibecheck-inputs: 200'\n";

#[test]
fn a_simulation_claim_without_a_report_does_not_drop_the_other_records() {
    let r = Repo::new(
        "records-sim-driver",
        &[("row.html", "<span>Reading</span>\n")],
    );
    let claims = "version = 0\n\
        [[claim]]\nid = \"names-link\"\nsays = \"Each collection name links to its collection.\"\n\
        [claim.test]\nrun = \"sh tests/link.sh\"\nfiles = [\"tests/link.sh\"]\nfails_with = \"AssertionError\"\n\
        [[claim]]\nid = \"random-rows-link\"\nsays = \"Random rows all link.\"\n\
        [claim.test]\nrun = \"sh tests/sim.sh\"\nfiles = [\"tests/sim.sh\"]\nfails_with = \"AssertionError\"\n\
        kind = \"simulation\"\n";
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", claims),
        ("tests/link.sh", LINK_TEST),
        ("tests/sim.sh", SIM_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    let ids = recorded(&r);
    assert!(
        ids == ["names-link", "random-rows-link"],
        "CLAIM-FAILED: verify did not commit a record for each claim it ran: {ids:?}\n{text}"
    );
    // The reportless run is a plain test: never broad evidence.
    let (_, claims_out) = r.vc(&["claims", "--json"]);
    let json = claims_out.lines().find(|l| l.starts_with('{')).unwrap();
    let v: Value = serde_json::from_str(json).unwrap();
    let sim = v["claims"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "random-rows-link")
        .unwrap();
    let strengths = sim["evidence"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["strength"].as_str())
        .collect::<Vec<_>>();
    assert!(
        !strengths.contains(&"shown_broadly"),
        "CLAIM-FAILED: a run with no simulation report counted as shown broadly: {strengths:?}"
    );
}
