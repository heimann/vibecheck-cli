//! Claim `runs-say-when-checks-change-global-settings-files` (claims.toml).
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
fn a_check_that_writes_global_settings_files_is_named_but_still_passes() {
    let r = Repo::new("global-files", &[("row.html", "<span>Reading</span>\n")]);
    std::fs::write(r.home().join(".gitconfig"), "[user]\n\tname = keep\n").unwrap();

    // Writing the files directly changes the machine: named, not refused.
    r.commit(&[(
        "vibecheck.toml",
        &config(
            "echo '[core]' >> \\\"$HOME/.gitconfig\\\" && echo x=1 >> \\\"$HOME/.npmrc\\\" && echo ok",
        ),
    )]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert_eq!(
        code, 0,
        "a changed global setting must not change the verdict:\n{text}"
    );
    assert!(
        text.contains(
            "not proven that the checks left global settings alone: ~/.gitconfig, ~/.npmrc changed"
        ),
        "CLAIM-FAILED: verify did not warn that a check changed ~/.gitconfig and ~/.npmrc:\n{text}"
    );
    let b = bundle(&r);
    assert_eq!(
        b["environment"]["global_settings_changed"],
        serde_json::json!(["~/.gitconfig", "~/.npmrc"]),
        "CLAIM-FAILED: the bundle does not record the changed files: {}",
        b["environment"]
    );
    let (_, shown) = r.vc(&["show", &bundle_path(&r)]);
    assert!(
        shown
            .contains("that the checks left global settings alone: ~/.gitconfig, ~/.npmrc changed"),
        "CLAIM-FAILED: show does not list it as not proven:\n{shown}"
    );

    // `git config --global` goes to the run's own copy: the machine's file
    // is unchanged, so nothing is named.
    let before = std::fs::read_to_string(r.home().join(".gitconfig")).unwrap();
    r.commit(&[(
        "vibecheck.toml",
        &config("git config --global vibecheck.test changed && echo ok"),
    )]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert_eq!(code, 0, "{text}");
    let after = std::fs::read_to_string(r.home().join(".gitconfig")).unwrap();
    assert!(
        after == before && !text.contains("global settings"),
        "CLAIM-FAILED: a check's git config --global reached the machine's ~/.gitconfig:\n{text}"
    );
    assert!(bundle(&r)["environment"]
        .get("global_settings_changed")
        .is_none());
}
