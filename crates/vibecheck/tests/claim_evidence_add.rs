//! Claim `evidence-add-checks-before-storing` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use std::path::{Path, PathBuf};

use claims_common::{link_claim, Repo, LINK_TEST};

/// Copies the one record verify committed for `names-link`, with its logs,
/// out of the repo into `to`. Returns the record's directory in the repo.
fn export(r: &Repo, to: &Path) -> String {
    let listing = r.out(&[
        "ls-tree",
        "-r",
        "--name-only",
        "HEAD",
        ".vibecheck/evidence/names-link",
    ]);
    let Some(record) = listing.lines().find(|p| p.ends_with("/record.json")) else {
        panic!("CLAIM-FAILED: verify committed no record to add: {listing:?}");
    };
    let dir = record.trim_end_matches("record.json").to_string();
    for path in listing.lines().filter(|p| p.starts_with(&dir)) {
        let out = to.join(&path[dir.len()..]);
        std::fs::create_dir_all(out.parent().unwrap()).unwrap();
        std::fs::write(out, r.show(path)).unwrap();
    }
    dir
}

fn scratch(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("vibecheck-evadd-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    p
}

#[test]
fn evidence_add_stores_only_records_the_checker_accepts() {
    let r = Repo::new("evidence-add", &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &link_claim("sh tests/link.sh")),
        ("tests/link.sh", LINK_TEST),
    ]);
    let (code, text) = r.vc(&["verify"]);
    assert_eq!(code, 0, "{text}");
    let good = scratch("good");
    let dir = export(&r, &good);
    r.git(&["rm", "-rqf", ".vibecheck/evidence"]);
    r.git(&["commit", "-qm", "drop records"]);

    let (code, text) = r.vc(&["evidence", "add", good.to_str().unwrap()]);
    let stored = r.out(&["ls-tree", "-r", "--name-only", "HEAD", &dir]);
    assert!(
        code == 0
            && text.contains("added test evidence for claim names-link: holds, shown")
            && stored.contains("record.json")
            && stored.contains(".log"),
        "CLAIM-FAILED: a good record was not checked and committed: {code}\n{text}\n{stored}"
    );

    // A record whose log was edited is refused, and nothing is committed.
    let bad = scratch("bad");
    export(&r, &bad);
    let log = bad.join("logs/after.log");
    let mut bytes = std::fs::read(&log).unwrap();
    bytes.extend_from_slice(b"edited\n");
    std::fs::write(&log, bytes).unwrap();
    r.git(&["rm", "-rqf", ".vibecheck/evidence"]);
    r.git(&["commit", "-qm", "drop records again"]);
    let before = r.out(&["rev-parse", "HEAD"]);
    let (code, text) = r.vc(&["evidence", "add", bad.to_str().unwrap()]);
    assert!(
        code == 1 && text.contains("refused") && r.out(&["rev-parse", "HEAD"]) == before,
        "CLAIM-FAILED: an edited record was stored: {code}\n{text}"
    );

    // A record about the claim's old wording is refused too.
    let reworded = link_claim("sh tests/link.sh").replace("links to", "opens");
    r.commit(&[("claims.toml", &reworded)]);
    let (code, text) = r.vc(&["evidence", "add", good.to_str().unwrap()]);
    assert!(
        code == 1 && text.contains("different wording"),
        "CLAIM-FAILED: a record about the old wording was stored: {code}\n{text}"
    );
    let _ = std::fs::remove_dir_all(good);
    let _ = std::fs::remove_dir_all(bad);
}
