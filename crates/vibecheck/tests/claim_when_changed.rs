//! Claim `checks-run-only-when-their-files-change` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

/// One check that always runs, and two slow ones for `ui/` that fail if
/// they run. All three together add up past the 7200 s run limit.
const CONFIG: &str = "version = 0\n[env]\npass = [\"PATH\"]\n\
[[check]]\nid = \"ok\"\nkind = \"test\"\nrun = \"echo ok\"\nrequired = true\n\
[[check]]\nid = \"ui-a\"\nkind = \"test\"\nrun = \"exit 1\"\nrequired = true\n\
timeout_secs = 3600\nwhen_changed = [\"ui/**\"]\n\
[[check]]\nid = \"ui-b\"\nkind = \"test\"\nrun = \"exit 1\"\nrequired = true\n\
timeout_secs = 3600\nwhen_changed = [\"ui/**\"]\n";

fn repo(name: &str) -> Repo {
    Repo::new(name, &[("vibecheck.toml", CONFIG), ("ui/row.html", "x\n")])
}

#[test]
fn checks_whose_files_did_not_change_are_skipped_and_named() {
    let r = repo("when-skip");
    r.commit(&[("a.txt", "b\n")]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code == 0 && text.contains("SKIPPED") && text.contains("ui-a, ui-b"),
        "CLAIM-FAILED: a change outside ui/ did not pass with both ui checks skipped and named: {code}\n{text}"
    );
    let (code, text) = r.vc(&["show", "HEAD"]);
    assert!(
        code == 0 && text.contains("skipped because none of their files changed: ui-a, ui-b"),
        "CLAIM-FAILED: show does not list the skipped checks as not proven: {code}\n{text}"
    );
}

#[test]
fn a_change_to_their_files_runs_them_and_the_limit_counts_them() {
    let r = repo("when-run");
    r.commit(&[("ui/row.html", "y\n")]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code != 0 && text.contains("more than the 7200 s"),
        "CLAIM-FAILED: a change in ui/ did not count both ui checks against the run limit: {code}\n{text}"
    );
}

#[test]
fn a_change_to_vibecheck_toml_runs_every_check() {
    let r = repo("when-config");
    let lighter = CONFIG.replace("timeout_secs = 3600", "timeout_secs = 60");
    r.commit(&[("vibecheck.toml", &lighter)]);
    let (code, text) = r.vc(&["verify"]);
    assert!(
        code != 0 && text.contains("running ui-a") && !text.contains("SKIPPED"),
        "CLAIM-FAILED: a change to vibecheck.toml skipped checks: {code}\n{text}"
    );
}
