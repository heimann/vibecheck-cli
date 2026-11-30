//! Claim `verify-writes-evidence-records` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};
use serde_json::Value;

/// `(outcome, strength)` of every record committed for `id` at HEAD whose
/// listed logs are all committed beside it. The full check (signature,
/// hashes, recomputed outcome) is in cli.rs, which needs the core's checker.
fn records(r: &Repo, id: &str) -> Vec<(String, Option<String>)> {
    let listing = r.out(&[
        "ls-tree",
        "-r",
        "--name-only",
        "HEAD",
        ".vibecheck/evidence",
    ]);
    let mut out = Vec::new();
    for path in listing.lines().filter(|p| p.ends_with("/record.json")) {
        let dir = path.trim_end_matches("record.json");
        if !dir.starts_with(&format!(".vibecheck/evidence/{id}/")) {
            continue;
        }
        let v: Value = serde_json::from_slice(&r.show(path)).unwrap();
        let logs_there = v["logs"].as_array().unwrap().iter().all(|l| {
            let p = format!("{dir}{}", l["path"].as_str().unwrap());
            listing.lines().any(|x| x == p)
        });
        if v["schema"] == "vibecheck/evidence/v1" && logs_there {
            out.push((
                v["outcome"].as_str().unwrap().to_string(),
                v["strength"].as_str().map(str::to_string),
            ));
        }
    }
    out
}

#[test]
fn verify_commits_a_checked_record_for_each_claim_it_ran() {
    let r = Repo::new("records", &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    let shown = records(&r, "names-link");
    assert!(
        shown.len() == 1 && shown[0] == ("holds".to_string(), Some("shown".to_string())),
        "CLAIM-FAILED: no committed, checking record saying shown: {shown:?}\n{text}"
    );

    // Breaking it later commits a broken record beside the shown one.
    r.commit(&[("row.html", "<span>Reading</span>\n")]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert_eq!(code, 1, "{text}");
    let all = records(&r, "names-link");
    let broken = all.iter().filter(|(o, _)| o == "broken").count();
    assert!(
        all.len() == 2 && broken == 1,
        "CLAIM-FAILED: breaking the claim did not commit a broken record: {all:?}"
    );
}
