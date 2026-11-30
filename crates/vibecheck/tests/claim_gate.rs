//! Claim `gate-reads-the-claim-graph` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};
use serde_json::Value;

fn gate(r: &Repo) -> (i32, Value) {
    let (code, text) = r.vc(&["gate", "--json"]);
    let json = text.lines().next().unwrap_or_default();
    (code, serde_json::from_str(json).unwrap_or(Value::Null))
}

fn state(v: &Value) -> &str {
    v["claims"][0]["state"].as_str().unwrap_or("none")
}

#[test]
fn gate_is_ready_only_when_every_claim_holds_for_this_change() {
    let r = Repo::new("gate", &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    let (code, v) = gate(&r);
    assert!(
        code == 0 && v["gate"]["ready"] == true && state(&v) == "holds",
        "CLAIM-FAILED: a shown claim with a passing run is not ready: {code} {v}"
    );

    // A later change touches what the claim depends on; its own old test
    // passing is all that vouches for it, so it is not ready.
    r.git(&["checkout", "-q", "main"]);
    r.git(&["merge", "-q", "--ff-only", "feature"]);
    r.git(&["checkout", "-qb", "next"]);
    r.commit(&[("row.html", "<a href=\"/c/2\">Reading</a>\n")]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "moved the link"]);
    assert_eq!(code, 0, "{text}");
    let (code, v) = gate(&r);
    assert!(
        code == 1 && state(&v) == "old_cases_only",
        "CLAIM-FAILED: a touched claim vouched for only by its old test was ready: {code} {v}"
    );

    // A record made for this code that cannot be checked might be one that
    // says broken. Edit the one at this code's dependencies: an unreadable
    // record made for other code reads out of date instead.
    let deps = v["claims"][0]["deps_sha256"].as_str().unwrap().to_string();
    let listing = r.out(&[
        "ls-tree",
        "-r",
        "--name-only",
        "HEAD",
        ".vibecheck/evidence",
    ]);
    let record = listing
        .lines()
        .filter(|p| p.ends_with("/record.json"))
        .find(|p| {
            let rec: Value = serde_json::from_slice(&r.show(p)).unwrap();
            rec["subject"]["deps_sha256"] == deps.as_str()
        })
        .unwrap_or_else(|| panic!("CLAIM-FAILED: verify wrote no record for this code: {listing}"));
    let r2 = format!("{}logs/after.log", record.trim_end_matches("record.json"));
    let mut log = r.show(&r2);
    log.extend_from_slice(b"edited\n");
    r.commit(&[(r2.as_str(), &String::from_utf8_lossy(&log))]);
    let (_, v) = gate(&r);
    let reasons = v["gate"]["reasons"].to_string();
    assert!(
        v["gate"]["ready"] == false && reasons.contains("cannot be checked"),
        "CLAIM-FAILED: an edited record was not named: {v}"
    );
}
