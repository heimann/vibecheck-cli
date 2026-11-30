//! Claim `config-sets-fixed-variables` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;
use serde_json::Value;

fn config(env: &str) -> String {
    format!(
        "version = 0\n[env]\n{env}\n[[check]]\nid = \"ok\"\nkind = \"test\"\n\
         run = \"test \\\"$CI\\\" = true && test \\\"$MIX_ENV\\\" = test\"\nrequired = true\n"
    )
}

#[test]
fn every_step_gets_the_values_env_set_names() {
    let r = Repo::new("env-set", &[("row.html", "<span>Reading</span>\n")]);
    r.commit(&[(
        "vibecheck.toml",
        &config("pass = [\"PATH\"]\nset = { CI = \"true\", MIX_ENV = \"test\" }"),
    )]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert!(
        code == 0,
        "CLAIM-FAILED: the check did not get CI and MIX_ENV from [env] set (exit {code}):\n{text}"
    );
    let head = r.out(&["rev-parse", "HEAD^"]);
    let path = format!(".vibecheck/out/{}/attestation.json", head.trim());
    let b: Value = serde_json::from_slice(&r.show(&path)).unwrap();
    let passed = b["environment"]["env_passed"].to_string();
    assert!(
        passed.contains("\"CI\"") && passed.contains("\"MIX_ENV\""),
        "CLAIM-FAILED: the bundle does not name the set variables: {passed}"
    );

    // A name both passed and set is a config error, not a silent choice.
    r.commit(&[(
        "vibecheck.toml",
        &config("pass = [\"PATH\", \"CI\"]\nset = { CI = \"true\", MIX_ENV = \"test\" }"),
    )]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert!(
        code != 0 && text.contains("CI is also in env.pass"),
        "CLAIM-FAILED: a variable both passed and set was accepted (exit {code}):\n{text}"
    );
}
