//! Claim `checks-get-their-own-global-git-config` (claims.toml).
#![allow(clippy::unwrap_used)]
mod claims_common;
use claims_common::Repo;

const MACHINE: &str = "[user]\n\tname = keep\n";

#[test]
fn a_checks_global_git_config_change_stays_in_the_run() {
    let r = Repo::new("run-gitconfig", &[("row.html", "<span>Reading</span>\n")]);
    std::fs::write(r.home().join(".gitconfig"), MACHINE).unwrap();
    // The check sees the machine's settings, then changes them.
    let run = "test \\\"$(git config --global user.name)\\\" = keep \
               && git config --global user.name changed && echo ok";
    r.commit(&[(
        "vibecheck.toml",
        &format!(
            "version = 0\n[env]\npass = [\"PATH\", \"HOME\"]\n[[check]]\nid = \"ok\"\n\
             kind = \"test\"\nrun = \"{run}\"\nrequired = true\n"
        ),
    )]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "x"]);
    assert_eq!(
        code, 0,
        "the check should read the machine's git config:\n{text}"
    );
    let after = std::fs::read_to_string(r.home().join(".gitconfig")).unwrap();
    assert!(
        after == MACHINE,
        "CLAIM-FAILED: a check's git config --global changed the machine's ~/.gitconfig:\n{after}"
    );
    assert!(!text.contains("global settings"), "{text}");
    let worktrees = r.home().join(".cache/vibecheck/worktrees");
    let left: Vec<_> = std::fs::read_dir(&worktrees)
        .map(|d| d.filter_map(Result::ok).map(|e| e.file_name()).collect())
        .unwrap_or_default();
    assert!(
        !left
            .iter()
            .any(|n| n.to_string_lossy().ends_with(".gitconfig")),
        "the run's copy was left behind: {left:?}"
    );
}
