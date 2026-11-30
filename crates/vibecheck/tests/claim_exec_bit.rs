//! Claim `copied-tests-keep-executable-bit` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::{link_claim, Repo, LINK_TEST};

#[test]
fn an_executable_test_script_runs_on_the_old_code() {
    let r = Repo::new("exec-bit", &[("row.html", "<span>Reading</span>\n")]);
    let claim = link_claim("./tests/link.sh");
    r.commit(&[
        ("row.html", "<a href=\"/c/1\">Reading</a>\n"),
        ("claims.toml", &claim),
        ("tests/link.sh", &format!("#!/bin/sh\n{LINK_TEST}")),
    ]);
    r.make_executable("tests/link.sh");
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code == 0 && text.contains("change shown"),
        "CLAIM-FAILED: an executable test could not run on the old code (exit {code}):\n{text}"
    );
}
