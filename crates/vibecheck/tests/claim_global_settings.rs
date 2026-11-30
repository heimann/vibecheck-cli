//! Claim `runs-say-when-checks-change-global-settings` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;
use serde_json::Value;

/// A config whose one check runs `run`, with HOME passed to it.
fn config(run: &str) -> String {
    format!(
        "version = 0\n[env]\npass = [\"PATH\", \"HOME\"]\n[[check]]\nid = \"ok\"\n\
         kind = \"test\"\nrun = \"{run}\"\nrequired = true\n"
    )
}

/// The bundle path of the commit before verify's proof commit.
fn bundle_path(r: &Repo) -> String {
    let head = r.out(&["rev-parse", "HEAD^"]);
    format!(".vibecheck/out/{}/attestation.json", head.trim())
}

fn bundle(r: &Repo) -> Value {
    serde_json::from_slice(&r.show(&bundle_path(r))).unwrap()
}

#[test]
fn a_check_that_edits_the_global_git_config_is_named_but_still_passes() {
    let r = Repo::new("global-settings", &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[(
        "vibecheck.toml",
        &config("git config --global vibecheck.test changed && echo ok"),
    )]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert_eq!(
        code, 0,
        "a changed global setting must not change the verdict:\n{text}"
    );
    assert!(
        text.contains(
            "not proven that the checks left global settings alone: ~/.gitconfig changed"
        ),
        "CLAIM-FAILED: verify did not warn that a check changed ~/.gitconfig:\n{text}"
    );
    let b = bundle(&r);
    assert_eq!(
        b["environment"]["global_settings_changed"],
        serde_json::json!(["~/.gitconfig"]),
        "CLAIM-FAILED: the bundle does not record the changed file: {}",
        b["environment"]
    );
    let (_, shown) = r.vc(&["show", &bundle_path(&r)]);
    assert!(
        shown.contains("that the checks left global settings alone: ~/.gitconfig changed"),
        "CLAIM-FAILED: show does not list it as not proven:\n{shown}"
    );

    // Control: a run whose checks leave global settings alone names nothing.
    r.commit(&[("vibecheck.toml", &config("echo ok"))]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert_eq!(code, 0, "{text}");
    assert!(!text.contains("global settings"), "{text}");
    assert!(bundle(&r)["environment"]
        .get("global_settings_changed")
        .is_none());
}
