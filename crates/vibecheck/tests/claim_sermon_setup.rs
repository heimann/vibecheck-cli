//! Claims `plain-vibecheck-prefers-a-newer-origin-main`,
//! `validate-calls-a-failed-run-failed-not-invalid` and
//! `nothing-to-show-says-it-once` (claims.toml), from setting vibecheck up on
//! a real repo.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
mod claims_common;
use claims_common::Repo;

#[test]
fn plain_vibecheck_compares_with_origin_main_when_local_main_is_behind() {
    let r = Repo::new("stale-main", &[("b.txt", "b\n")]);
    // Upstream gained ten files that local main never fetched.
    r.git(&["checkout", "-q", "-b", "upstream", "main"]);
    let many: Vec<(String, String)> = (0..10)
        .map(|i| (format!("up{i}.txt"), format!("{i}\n")))
        .collect();
    let files: Vec<(&str, &str)> = many.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    r.commit(&files);
    let up = r.out(&["rev-parse", "HEAD"]);
    r.git(&["update-ref", "refs/remotes/origin/main", up.trim()]);
    // The change starts from origin/main and touches one file.
    r.git(&["checkout", "-q", "-b", "change", up.trim()]);
    r.git(&["branch", "-q", "-D", "upstream"]);
    r.commit(&[("b.txt", "c\n")]);
    let (code, text) = r.vc(&["--nothing-to-show", "one line"]);
    assert!(
        code == 0 && text.contains("comparing against origin/main") && text.contains(": 1 files,"),
        "CLAIM-FAILED: plain vibecheck compared with a local main that is behind origin/main \
         (exit {code}):\n{text}"
    );
}

#[test]
fn validate_calls_an_authentic_failed_run_failed() {
    let failing = "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\n\
                   kind = \"test\"\nrun = \"exit 1\"\nrequired = true\n";
    let r = Repo::new("validate-failed", &[("b.txt", "b\n")]);
    r.commit(&[("vibecheck.toml", failing)]);
    let (code, _) = r.vc(&["verify", "--nothing-to-show", "breaks the check"]);
    assert_ne!(code, 0);
    let change = r.out(&["rev-parse", "HEAD^"]);
    let dir = format!(".vibecheck/out/{}", change.trim());
    let (code, text) = r.vc(&["validate", &dir, "--commit", change.trim()]);
    assert!(
        code != 0 && text.contains("FAILED: an authentic record") && !text.contains("INVALID"),
        "CLAIM-FAILED: validate made an authentic failed run read as invalid (exit {code}):\n{text}"
    );
}

#[test]
fn nothing_to_show_does_not_also_say_the_change_is_unproven() {
    let r = Repo::new("nothing-to-show", &[("b.txt", "b\n")]);
    r.commit(&[("b.txt", "c\n")]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "adds vibecheck"]);
    assert!(
        code == 0
            && text.contains("the reason is not checked")
            && !text.contains("that the change does what it was meant to do"),
        "CLAIM-FAILED: a run with a reason to show nothing still said the change is \
         unproven (exit {code}):\n{text}"
    );
}
