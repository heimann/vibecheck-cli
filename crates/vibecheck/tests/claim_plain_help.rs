//! Claim `help-and-first-errors-are-plain` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

fn vibecheck(args: &[&str]) -> (i32, String, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_vibecheck"))
        .args(args)
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn help_is_short_succeeds_and_points_to_every_option() {
    for flag in ["help", "--help", "-h"] {
        let (code, out, err) = vibecheck(&[flag]);
        assert!(
            code == 0
                && err.is_empty()
                && out.lines().count() <= 16
                && out.contains("vibecheck adopt")
                && out.contains("vibecheck help all")
                && !out.contains("bundle"),
            "CLAIM-FAILED: vibecheck {flag} (exit {code}) printed:\n{out}{err}"
        );
    }
    let (code, out, _) = vibecheck(&["help", "all"]);
    assert!(
        code == 0 && out.contains("vibecheck verify") && out.contains("vibecheck submit"),
        "CLAIM-FAILED: vibecheck help all (exit {code}) printed:\n{out}"
    );
}

#[test]
fn a_usage_error_says_what_is_wrong_without_the_whole_option_list() {
    let (code, _, err) = vibecheck(&["init", "extra"]);
    assert!(
        code == 2 && err.lines().count() <= 3 && err.contains("vibecheck help"),
        "CLAIM-FAILED: a usage error (exit {code}) printed:\n{err}"
    );
}

#[test]
fn an_unknown_name_reads_as_a_sentence() {
    let r = Repo::new("plain-unknown", &[("a.txt", "x\n")]);
    let (code, text) = r.vc(&["bogus"]);
    assert!(
        code == 2 && text.contains("no commit or branch called \"bogus\""),
        "CLAIM-FAILED: an unknown name (exit {code}) printed:\n{text}"
    );
}

#[test]
fn a_first_commit_on_main_says_there_is_nothing_to_compare_with_yet() {
    let r = Repo::new("plain-no-base", &[("a.txt", "x\n")]);
    r.git(&["checkout", "-q", "main"]);
    r.commit(&[("docs.md", "how to run\n")]);
    let (code, text) = r.vc(&["--nothing-to-show", "docs only"]);
    assert!(
        code == 2
            && text.contains("nothing to compare this change with yet")
            && text.contains("--base HEAD~1")
            && !text.contains("origin/HEAD"),
        "CLAIM-FAILED: the missing base (exit {code}) read:\n{text}"
    );
}

#[test]
fn signed_out_logout_is_not_an_error_and_whoami_says_how_to_sign_in() {
    let r = Repo::new("plain-signed-out", &[("a.txt", "x\n")]);
    let (code, text) = r.vc(&["logout"]);
    assert!(
        code == 0 && text.contains("Not signed in."),
        "CLAIM-FAILED: logout while signed out (exit {code}) printed:\n{text}"
    );
    let (code, text) = r.vc(&["whoami"]);
    assert!(
        text.contains("not signed in")
            && text.contains("team server")
            && !text.contains("anywhere"),
        "CLAIM-FAILED: whoami while signed out (exit {code}) printed:\n{text}"
    );
}
