//! Claim `plain-vibecheck-finds-the-base-and-names-it` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

#[test]
fn a_repo_whose_main_branch_is_master_compares_against_master() {
    let r = Repo::new("base-master", &[("row.html", "x\n")]);
    r.git(&["branch", "-m", "main", "master"]);
    let base = r.out(&["rev-parse", "master"]);
    r.commit(&[("docs.md", "how to run\n")]);
    let (code, text) = r.vc(&["--nothing-to-show", "docs only"]);
    assert!(
        code == 0
            && text.contains("comparing against master")
            && text.contains(&format!("compared with {}", &base.trim()[..12])),
        "CLAIM-FAILED: plain vibecheck did not compare against master (exit {code}):\n{text}"
    );
}

#[test]
fn a_change_on_main_with_nothing_upstream_is_refused_not_compared_with_itself() {
    let r = Repo::new("base-itself", &[("row.html", "x\n")]);
    r.git(&["checkout", "-q", "main"]);
    r.commit(&[("docs.md", "how to run\n")]);
    let (code, text) = r.vc(&["--nothing-to-show", "docs only"]);
    let wrote = r.out(&["log", "--format=%s", "-1"]);
    assert!(
        code == 2 && text.contains("--base HEAD~1") && !wrote.starts_with("vibecheck:"),
        "CLAIM-FAILED: a change was compared with itself instead of refused (exit {code}):\n{text}"
    );
}

#[test]
fn uncommitted_changes_are_refused_before_any_base_question() {
    // feature still equals main, and the change is not committed yet.
    let r = Repo::new("base-dirty", &[("row.html", "x\n")]);
    r.write(&[("docs.md", "how to run\n")]);
    let (code, text) = r.vc(&[]);
    assert!(
        code == 3 && !text.contains("this change itself"),
        "CLAIM-FAILED: uncommitted changes were not refused first (exit {code}):\n{text}"
    );
}
