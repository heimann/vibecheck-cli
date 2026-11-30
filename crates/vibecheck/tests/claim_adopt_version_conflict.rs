//! Claim `adopt-warns-when-version-checks-conflict` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::process::Command;

const WORKFLOW: &str = concat!(
    "on:\n  push:\n    branches: [main]\n  pull_request:\n",
    "jobs:\n",
    "  compat:\n    runs-on: ubuntu-latest\n    steps:\n",
    "      - uses: actions/setup-go@v5\n        with:\n          go-version: '1.21'\n",
    "      - run: go vet ./...\n",
    "  unit:\n    runs-on: ubuntu-latest\n    strategy:\n      matrix:\n        go-version: ['1.19', '1.21']\n    steps:\n",
    "      - uses: actions/setup-go@v5\n        with:\n          go-version: ${{ matrix.go-version }}\n",
    "      - run: go test ./...\n",
);

fn adopt(name: &str, extra: &[&str]) -> (String, String) {
    let root = std::env::temp_dir().join(format!(
        "vibecheck-claim-goconf-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("home")).unwrap();
    std::fs::create_dir_all(root.join("repo/.github/workflows")).unwrap();
    std::fs::write(root.join("repo/.github/workflows/ci.yml"), WORKFLOW).unwrap();
    let run = |program: &str, args: &[&str]| {
        let out = Command::new(program)
            .args(args)
            .current_dir(root.join("repo"))
            .env("HOME", root.join("home"))
            .env_remove("XDG_CONFIG_HOME")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    run("git", &["init", "-q", "-b", "main", "."]);
    run("git", &["add", "-A"]);
    run("git", &["commit", "-qm", "ci"]);
    let mut args = vec!["adopt", "--no-github"];
    args.extend_from_slice(extra);
    let text = run(env!("CARGO_BIN_EXE_vibecheck"), &args);
    let config = std::fs::read_to_string(root.join("repo/vibecheck.toml")).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&root);
    (text, config)
}

#[test]
fn two_jobs_wanting_different_go_versions_are_called_out() {
    let (text, config) = adopt("conflict", &[]);
    assert!(
        config.contains("CI uses go 1.19") && config.contains("CI uses go 1.21"),
        "setup: adopt should write both version checks:\n{config}\n{text}"
    );
    let warning = text
        .lines()
        .find(|l| l.contains("WARNING"))
        .unwrap_or_default();
    assert!(
        warning.contains("go 1.19") && warning.contains("go 1.21") && warning.contains("--matrix"),
        "CLAIM-FAILED: adopt wrote go version checks no machine can both pass, without saying so:\n{text}"
    );
}

#[test]
fn one_matrix_combination_that_agrees_gives_no_warning() {
    let (text, config) = adopt("agree", &["--matrix", "go-version=1.21"]);
    assert!(
        !config.contains("CI uses go 1.19") && !text.contains("WARNING"),
        "CLAIM-FAILED: adopt warned although every version check agrees:\n{text}\n{config}"
    );
}
