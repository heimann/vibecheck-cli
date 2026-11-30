//! Claim `saved-login-never-leaves-in-a-proof` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

const TOKEN: &str = "vct_saved_login_secret_0123456789";

#[test]
fn a_check_that_prints_the_saved_login_gets_no_committed_proof() {
    let r = Repo::new("login-secret", &[("b.txt", "b\n")]);
    let dir = r.home().join(".config/vibecheck");
    std::fs::create_dir_all(&dir).unwrap();
    let creds = dir.join("credentials.json");
    std::fs::write(
        &creds,
        format!(
            "{{\"schema\":\"vibecheck/credentials/v0\",\"servers\":{{\"http://127.0.0.1:9\":\
             {{\"expires_at\":null,\"kind\":\"person\",\"member\":\"octo\",\"scopes\":[\"read\"],\
             \"team\":\"acme\",\"token\":\"{TOKEN}\",\"token_id\":\"t1\"}}}}}}\n"
        ),
    )
    .unwrap();
    // A check that reads the saved login and prints it into its log.
    let config = format!(
        "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"ok\"\nkind = \"test\"\n\
         run = \"cat '{}'\"\nrequired = true\n",
        creds.display()
    );
    r.commit(&[("vibecheck.toml", &config)]);
    let (code, text) = r.vc(&[
        "verify",
        "--base",
        "main",
        "--nothing-to-show",
        "config only",
    ]);
    let committed = r.out(&["log", "-1", "--format=%s"]);
    let tracked = r.out(&["ls-files", ".vibecheck"]);
    let mut shown = String::new();
    for f in tracked.lines() {
        shown.push_str(&String::from_utf8_lossy(&r.show(f)));
    }
    assert!(
        !committed.starts_with("vibecheck:") && !shown.contains(TOKEN),
        "CLAIM-FAILED: the saved login's token went into a committed proof (verify exit {code}):\n{committed}\n{text}"
    );
    assert!(
        text.contains("the saved login for http://127.0.0.1:9") && !text.contains(TOKEN),
        "CLAIM-FAILED: verify did not say the logs hold the saved login, or printed it:\n{text}"
    );
}
