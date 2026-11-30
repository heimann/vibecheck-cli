//! Claim `claims-flag-reads-another-claims-file` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};

/// The link claim, depending only on the row, so moving the claims file
/// leaves its record current.
fn claim() -> String {
    link_claim("sh tests/link.sh")
        .replace("[claim.test]", "depends_on = [\"row.html\"]\n[claim.test]")
}

/// A repo whose claim names-link got a record from verify, then moved from
/// the root claims.toml into `sub/claims.toml`, word for word.
fn moved(name: &str) -> (Repo, String) {
    let r = Repo::new(name, &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &claim()),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    let record = r
        .out(&["ls-files", ".vibecheck/evidence/names-link"])
        .lines()
        .find(|l| l.ends_with("/record.json"))
        .unwrap()
        .to_string();
    r.git(&["rm", "-q", "claims.toml"]);
    r.commit(&[("sub/claims.toml", &claim())]);
    (r, record)
}

fn claim_ids(r: &Repo, extra: &[&str]) -> (String, Vec<String>) {
    let mut args = vec!["claims", "--json"];
    args.extend_from_slice(extra);
    let (_, text) = r.vc(&args);
    let v: serde_json::Value =
        serde_json::from_str(text.lines().next().unwrap_or_default()).unwrap_or_default();
    let ids = v["claims"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            format!(
                "{}={}",
                c["id"].as_str().unwrap_or(""),
                c["state"].as_str().unwrap_or("")
            )
        })
        .collect();
    (v["claims_file"].as_str().unwrap_or("none").to_string(), ids)
}

#[test]
fn claims_flag_reads_and_keeps_claims_from_another_file() {
    let (r, record) = moved("claims-path");
    let (code, text) = r.vc(&["evidence", "add", &record]);
    assert!(
        code != 0 && text.contains("no claims.toml at HEAD"),
        "the root claims.toml should be gone: {code}\n{text}"
    );
    let (code, text) = r.vc(&["evidence", "add", &record, "--claims", "sub/claims.toml"]);
    assert!(
        code == 0,
        "CLAIM-FAILED: evidence add --claims sub/claims.toml refused a record for a claim it defines: {code}\n{text}"
    );
    let (file, ids) = claim_ids(&r, &["--claims", "sub/claims.toml"]);
    assert!(
        file == "sub/claims.toml" && ids == ["names-link=holds"],
        "CLAIM-FAILED: claims --claims did not report the claim from sub/claims.toml as holding: {file} {ids:?}"
    );
    let (file, ids) = claim_ids(&r, &[]);
    assert!(
        file == "claims.toml" && ids.is_empty(),
        "CLAIM-FAILED: without --claims the report should read only the root claims.toml: {file} {ids:?}"
    );
    let (code, text) = r.vc(&["gate", "--claims", "../claims.toml"]);
    assert!(
        code != 0 && text.contains("path from the repo root"),
        "CLAIM-FAILED: gate accepted a claims file outside the repo: {code}\n{text}"
    );
}
