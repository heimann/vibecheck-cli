//! Claim `adopt-first-run-says-only-what-applies` (claims.toml).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::PathBuf;
use std::process::Command;

struct Repo(PathBuf);

impl Repo {
    fn new(name: &str, files: &[(&str, &str)]) -> Repo {
        let root = std::env::temp_dir().join(format!(
            "vibecheck-claim-first-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("repo")).unwrap();
        let r = Repo(root);
        for (path, text) in files {
            let p = r.0.join("repo").join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        r.run("git", &["init", "-q", "-b", "main", "."]);
        r.run("git", &["add", "-A"]);
        r.run("git", &["commit", "-qm", "init"]);
        r
    }

    fn run(&self, program: &str, args: &[&str]) -> (i32, String) {
        let out = Command::new(program)
            .args(args)
            .current_dir(self.0.join("repo"))
            .env("HOME", self.0.join("home"))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap(), text)
    }

    fn adopt(&self) -> String {
        let (code, text) = self.run(env!("CARGO_BIN_EXE_vibecheck"), &["adopt", "--no-github"]);
        assert_eq!(code, 0, "setup: adopt failed:\n{text}");
        text
    }

    fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.0.join("repo").join(path)).unwrap()
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn with_no_ci_adopt_shows_no_empty_ci_sections_or_github_advice() {
    let r = Repo::new(
        "no-ci",
        &[("package.json", "{\"scripts\":{\"test\":\"node --test\"}}\n")],
    );
    let text = r.adopt();
    assert!(
        text.contains("no CI files")
            && !text.contains("CI jobs\n")
            && !text.contains("Side by side")
            && !text.contains("each job below says why")
            && !text.contains("gh auth login")
            && text.contains("this project's own test and lint commands"),
        "CLAIM-FAILED: adopt on a repo with no CI printed sections or advice that do not apply:\n{text}"
    );
    let next = text.split("\nNext\n").nth(1).unwrap_or_default();
    let config = r.read("vibecheck.toml");
    assert!(
        next.lines().next().unwrap_or_default().contains("own test and lint commands")
            && !text.contains("cargo")
            && config.contains("# [[setup]]"),
        "CLAIM-FAILED: with no CI, adopt did not first say to make the checks the project's own, or its starter shows no setup step:\n{text}\n{config}"
    );
    let agents = r.read("AGENTS.md");
    assert!(
        !agents.contains(".github/workflows")
            && !agents.contains("--base origin/main")
            && agents.contains("no CI")
            && agents.contains("3. Run `vibecheck`."),
        "CLAIM-FAILED: the AGENTS.md section adopt wrote for a repo with no CI or remote names CI or a remote it lacks:\n{agents}"
    );
}

#[test]
fn next_names_only_the_files_adopt_changed_and_the_first_run() {
    let workflow = "on: push\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: ./check.sh\n";
    let r = Repo::new(
        "next",
        &[
            (".github/workflows/ci.yml", workflow),
            (".gitignore", ".vibecheck/\n"),
        ],
    );
    let text = r.adopt();
    let next = text.split("\nNext\n").nth(1).unwrap_or_default();
    let first = next.lines().next().unwrap_or_default();
    assert!(
        first.contains("git add vibecheck.toml claims.toml AGENTS.md)")
            && first.contains("vibecheck --nothing-to-show \"adds vibecheck\"")
            && !first.contains("run it again"),
        "CLAIM-FAILED: adopt's first next step did not name only the changed files and the first run:\n{text}"
    );
}

#[test]
fn the_starter_claims_file_has_no_trailing_whitespace() {
    let r = Repo::new("ws", &[("package.json", "{}\n")]);
    r.adopt();
    for name in ["claims.toml", "AGENTS.md"] {
        let file = r.read(name);
        let bad: Vec<&str> = file
            .lines()
            .filter(|l| l.ends_with(' ') || l.ends_with('\t'))
            .collect();
        assert!(
            bad.is_empty(),
            "CLAIM-FAILED: {name} that adopt wrote has lines ending in whitespace: {bad:?}"
        );
    }
}

#[test]
fn agents_md_names_the_test_check_not_the_install_step() {
    let workflow = concat!(
        "on:\n  push:\n    branches: [main]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n",
        "      - run: npm install\n",
        "      - run: npm test\n",
    );
    let r = Repo::new("test-command", &[(".github/workflows/ci.yml", workflow)]);
    r.adopt();
    let agents = r.read("AGENTS.md");
    let line = agents
        .lines()
        .find(|l| l.contains("runs its tests as"))
        .unwrap_or_default();
    assert!(
        line.contains("npm test") && !line.contains("npm install"),
        "CLAIM-FAILED: AGENTS.md names the wrong command as how the tests run: {line:?}\n{agents}"
    );
}
