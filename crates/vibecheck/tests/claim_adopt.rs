//! Claims `adopt-mirrors-github-actions-as-plainly-named-commands`, `adopt-switch-off-needs-agreement`,
//! `adopt-quiet-npm-flags-still-mirror`, `adopt-verdicts-are-coloured-by-meaning`,
//! `adopt-reads-gitlab-and-circleci-files`, `adopt-fills-in-workflow-expressions`,
//! `adopt-replays-what-ci-finished`, `adopt-keeps-checks-out-of-machine-setup`,
//! `adopt-database-setup-does-not-block-comparing`, `adopt-counts-failures-in-jobs-with-services`,
//! `adopt-setup-crashes-are-not-evidence`, `adopt-compares-gitlab-and-circleci-results`,
//! `adopt-compares-gitlab-merge-request-pipelines`, `adopt-uses-circlecis-job-names`
//! `adopt-agents-run-tests-the-repos-way`, `adopt-keeps-a-repos-own-agent-instructions`,
//! `adopt-follows-the-scripts-ci-runs-checks-through`, `adopt-claim-tests-run-whole-not-one-partition`
//! `adopt-next-steps-say-the-gate-waits-for-a-claim`, `adopt-ci-breakdowns-count-neither-way`,
//! `adopt-lists-every-run-with-its-reason`, `adopt-replay-again-redoes-a-kept-replay` and
//! `adopt-each-replay-gets-its-own-database`, `adopt-parallel-step-commands-count-on-their-own` and
//! `adopt-finds-postgres-through-pg-config`
//! (claims.toml). A scratch repo with a GitHub Actions workflow, and a fake
//! `gh` on PATH that answers GitHub's API from files the test writes, so
//! CI's results are whatever each test says they were.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

const WORKFLOW: &str = "name: CI\non:\n  push:\n    branches: [main]\n  pull_request:\n\
jobs:\n  test:\n    name: Unit tests\n    runs-on: ubuntu-latest\n    steps:\n\
\x20     - uses: actions/checkout@v4\n      - uses: actions/cache@v4\n        with:\n          path: deps\n\
\x20     - name: Run the tests\n        run: ./check.sh\n        env:\n          MODE: strict\n\
\x20 release:\n    runs-on: ubuntu-latest\n    environment: production\n    steps:\n      - run: ./deploy.sh\n\
\x20 docs:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: someone/publish-docs@v2\n";

/// Passes when status.txt says ok and MODE reached it.
const CHECK: &str = "#!/bin/sh\ntest \"$MODE\" = strict && grep -qx ok status.txt\n";

struct Repo {
    root: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Repo {
        let root = std::env::temp_dir().join(format!(
            "vibecheck-claim-adopt-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "repo", "bin", "gh"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let gh = "#!/bin/sh\n# gh api -H <accept> <path>\npath=\"$4\"\ndir=\"$(dirname \"$0\")/../gh\"\n\
                  case \"$path\" in\n  *\"/jobs\"*) id=${path#*runs/}; id=${id%%/*}; cat \"$dir/jobs-$id.json\" ;;\n\
                  \x20 *\"event=push\"*\"page=1\"*) cat \"$dir/runs.json\" ;;\n  *) echo '{\"workflow_runs\":[]}' ;;\nesac\n";
        let gh_path = root.join("bin/gh");
        std::fs::write(&gh_path, gh).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&gh_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let r = Repo { root };
        r.git(&["init", "-q", "-b", "main", "."]);
        r.git(&[
            "remote",
            "add",
            "origin",
            "https://github.com/example/app.git",
        ]);
        r.write(".github/workflows/ci.yml", WORKFLOW);
        r.write("check.sh", CHECK);
        std::fs::set_permissions(
            r.repo().join("check.sh"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
        r.write("status.txt", "ok\n");
        r.git(&["add", "-A"]);
        r.git(&["commit", "-qm", "init"]);
        r
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn write(&self, path: &str, text: &str) {
        let p = self.repo().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        let path = format!(
            "{}:{}",
            self.root.join("bin").display(),
            std::env::var("PATH").unwrap()
        );
        c.args(args)
            .current_dir(self.repo())
            .env("HOME", self.root.join("home"))
            .env("PATH", path)
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t");
        c
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.command("git", args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(&self, status: &str) -> String {
        self.write("status.txt", status);
        self.git(&["commit", "-qam", status.trim()]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn vc(&self, args: &[&str]) -> (i32, String) {
        let out = self.command(BIN, args).output().unwrap();
        let text = format!(
            "{}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap(), text)
    }

    /// GitHub says CI ran on each commit, newest first, with this result.
    fn ci_said(&self, runs: &[(&str, &str)]) {
        let gh = self.root.join("gh");
        let mut list = Vec::new();
        for (i, (sha, said)) in runs.iter().enumerate() {
            let id = 1000 - i;
            // "failure/cancelled": the run failed, its job was cancelled.
            let (conclusion, job_c) = said.split_once('/').unwrap_or((said, said));
            let conclusion = conclusion.trim_end_matches("@cache");
            list.push(format!(
                "{{\"id\":{id},\"path\":\".github/workflows/ci.yml\",\"event\":\"push\",\"head_sha\":\"{sha}\",\
                 \"conclusion\":\"{conclusion}\",\"run_attempt\":1,\"html_url\":\"https://github.com/example/app/actions/runs/{id}\"}}"
            ));
            let step = |n: u32, name: &str, c: &str| {
                format!("{{\"number\":{n},\"name\":\"{name}\",\"conclusion\":\"{c}\"}}")
            };
            // As GitHub does, a job that starts services has an
            // "Initialize containers" step 2, and its own steps follow.
            let workflow = std::fs::read_to_string(self.repo().join(".github/workflows/ci.yml"))
                .unwrap_or_default();
            let mut steps = vec![step(1, "Set up job", "success")];
            let mut n = 2;
            if workflow.contains("    services:") {
                steps.push(step(2, "Initialize containers", "success"));
                n = 3;
            }
            // "failure@cache": CI's cache step failed, so its tests never ran.
            let (job_c, cache_c, tests_c) = match job_c.strip_suffix("@cache") {
                Some(c) => (c, c, "skipped"),
                None => (job_c, "success", job_c),
            };
            for (name, c) in [
                ("Run actions/checkout@v4", "success"),
                ("Run actions/cache@v4", cache_c),
            ] {
                steps.push(step(n, name, c));
                n += 1;
            }
            if workflow.contains("Audit dependencies") {
                steps.push(step(n, "Audit dependencies", "success"));
                n += 1;
            }
            if workflow.contains("Create and migrate database") {
                steps.push(step(n, "Create and migrate database", "success"));
                n += 1;
            }
            steps.push(step(n, "Run the tests", tests_c));
            let jobs = format!(
                "{{\"jobs\":[{{\"name\":\"Unit tests\",\"conclusion\":\"{job_c}\",\"html_url\":\"https://github.com/example/app/actions/runs/{id}/job/1\",\
                 \"steps\":[{}]}},{{\"name\":\"docs\",\"conclusion\":\"success\",\"html_url\":\"x\",\"steps\":[]}}]}}",
                steps.join(",")
            );
            std::fs::write(gh.join(format!("jobs-{id}.json")), jobs).unwrap();
        }
        std::fs::write(
            gh.join("runs.json"),
            format!("{{\"workflow_runs\":[{}]}}", list.join(",")),
        )
        .unwrap();
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The report line for a job, such as `[~] NOT YET  ci.yml / Unit tests`.
fn line_for<'a>(text: &'a str, job: &str) -> &'a str {
    text.lines()
        .find(|l| l.trim_start().starts_with('[') && l.ends_with(&format!("/ {job}")))
        .unwrap_or("(no line)")
}

#[test]
fn adopt_turns_ci_into_checks_named_by_their_steps() {
    let r = Repo::new("mirror");
    let (code, text) = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    let agents = std::fs::read_to_string(r.repo().join("AGENTS.md")).unwrap_or_default();
    assert!(
        code == 0
            && config.contains("# CI: ci.yml / Unit tests / Run the tests")
            && config.contains("run = \"export MODE=strict && ./check.sh\"")
            && config.contains("set = { CI = \"true\" }")
            && !config.contains("GIT_CONFIG_GLOBAL")
            && agents.contains("vibecheck verify --base origin/main")
            && agents.contains("claims.toml")
            && Path::new(&r.repo().join("claims.toml")).exists()
            && line_for(&text, "Unit tests").contains("[~] NOT YET")
            && line_for(&text, "release").contains("[-] KEEP IN CI")
            && line_for(&text, "docs").contains("[ ] NOT MIRRORED")
            && text.contains("someone/publish-docs"),
        "CLAIM-FAILED: vibecheck adopt did not turn the workflow into checks (exit {code}):\n{text}\n--- vibecheck.toml ---\n{config}"
    );
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let (code, verify) = r.vc(&[
        "verify",
        "--base",
        "HEAD~1",
        "--nothing-to-show",
        "adopting CI",
    ]);
    assert!(
        code == 0 && verify.contains("run-the-tests") && !verify.contains("test-run-the-tests"),
        "CLAIM-FAILED: the checks adopt wrote did not run and pass (exit {code}):\n{verify}"
    );
    let (_, again) = r.vc(&["adopt", "--no-github"]);
    let agents2 = std::fs::read_to_string(r.repo().join("AGENTS.md")).unwrap();
    assert!(
        agents2 == agents && again.contains("kept vibecheck.toml"),
        "CLAIM-FAILED: a second adopt changed what the first wrote:\n{again}"
    );
}

#[test]
fn a_job_is_safe_to_switch_off_only_after_agreeing_runs_including_a_failure() {
    let r = Repo::new("switch");
    let (code, text) = r.vc(&["adopt", "--no-github"]);
    assert!(
        code == 0,
        "CLAIM-FAILED: vibecheck adopt did not run (exit {code}):\n{text}"
    );
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good1 = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let good2 = r.commit("ok\n");

    // Passes alone are not enough, however many agree.
    r.ci_said(&[(&good2, "success"), (&good1, "success")]);
    let (_, only_passes) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    // Then CI's failure on `bad`, which vibecheck also catches.
    r.ci_said(&[(&good2, "success"), (&bad, "failure"), (&good1, "success")]);
    let (_, with_failure) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    let replays = r.git(&["ls-tree", "-r", "--name-only", "HEAD", ".vibecheck/adopt"]);
    // A CI result vibecheck contradicts: CI passed `bad`.
    r.ci_said(&[(&good2, "success"), (&bad, "success"), (&good1, "success")]);
    let (_, contradicted) = r.vc(&["adopt", "--need", "2"]);
    assert!(
        line_for(&only_passes, "Unit tests").contains("[~] NOT YET")
            && only_passes.contains("2 runs agree (none of them a failure both caught)")
            && line_for(&with_failure, "Unit tests").contains("[+] SAFE TO SWITCH OFF")
            && with_failure.contains("3 runs agree (1 of them a failure both caught)")
            && line_for(&with_failure, "docs").contains("[ ] NOT MIRRORED")
            && replays.lines().filter(|l| l.ends_with("attestation.json")).count() == 3
            && line_for(&contradicted, "Unit tests").contains("[X] DISAGREES")
            && contradicted.contains("vibecheck failed `./check.sh`; CI passed"),
        "CLAIM-FAILED: switch-off verdicts do not follow the runs:\n--- passes only ---\n{only_passes}\n\
         --- with a failure ---\n{with_failure}\n--- replays ---\n{replays}\n--- contradicted ---\n{contradicted}"
    );
}

#[test]
fn failures_on_cis_machine_neither_agree_nor_use_replays() {
    let r = Repo::new("apart");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good1 = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let good2 = r.commit("ok\n");
    // CI failed on its own machine (a cache step) before its tests ran;
    // vibecheck fails the tests there.
    r.ci_said(&[
        (&good2, "success"),
        (&bad, "failure@cache"),
        (&good1, "success"),
    ]);
    let (_, unasked) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    let replays = r.git(&["ls-tree", "-r", "--name-only", "HEAD", ".vibecheck/adopt"]);
    // Asked for, it is replayed, and still does not agree.
    let (_, asked) = r.vc(&["adopt", "--replay-commit", &bad, "--need", "2"]);
    assert!(
        !replays.contains(&format!(".vibecheck/adopt/{bad}/"))
            && unasked.contains("2 runs agree (none of them a failure both caught)")
            && asked.contains("2 runs agree (none of them a failure both caught)")
            && !asked.contains("3 runs agree")
            && asked.contains("which CI never reached there")
            && line_for(&asked, "Unit tests").contains("[~] NOT YET"),
        "CLAIM-FAILED: a failure on CI's own machine was replayed unasked or counted as agreeing:\n\
         --- unasked ---\n{unasked}\n--- replays ---\n{replays}\n--- asked ---\n{asked}"
    );
}

#[test]
fn replays_skip_failures_on_cis_own_machine() {
    let r = Repo::new("pick");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let machine = r.commit("ok\nagain\n");
    // Newest first: CI failed on its own machine at `machine`, failed its
    // tests at `bad`, and passed `good`.
    r.ci_said(&[
        (&machine, "failure@cache"),
        (&bad, "failure"),
        (&good, "success"),
    ]);
    let (_, text) = r.vc(&["adopt", "--replay", "1", "--replay-commit", &good]);
    let replays = r.git(&["ls-tree", "-r", "--name-only", "HEAD", ".vibecheck/adopt"]);
    let has = |c: &str| replays.contains(&format!(".vibecheck/adopt/{}", &c[..12]));
    assert!(
        has(&good) && has(&bad) && !has(&machine),
        "CLAIM-FAILED: replays went to a failure on CI's own machine instead of one a check caught:\n\
         {replays}\n{text}"
    );
}

#[test]
fn a_replay_runs_again_when_vibecheck_toml_changed() {
    let r = Repo::new("again");
    let _ = r.vc(&["adopt", "--no-github"]);
    // A setup step that fails on every commit: replays say nothing.
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap();
    r.write(
        "vibecheck.toml",
        &format!("{config}\n[[setup]]\nrun = \"false\"\n"),
    );
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    r.ci_said(&[(&bad, "failure"), (&good, "success")]);
    let (_, first) = r.vc(&["adopt", "--replay-commit", &bad, "--need", "1"]);
    // The setup step fixed: the replay of `bad` runs again and now
    // catches the failure CI caught.
    r.write("vibecheck.toml", &config);
    r.git(&["commit", "-qam", "fix setup"]);
    let (_, second) = r.vc(&["adopt", "--replay-commit", &bad, "--need", "1"]);
    assert!(
        first.contains("setup failed")
            && second.contains("1 run agrees (1 of them a failure both caught)")
            && second.contains("again with this vibecheck.toml"),
        "CLAIM-FAILED: a replay made with an earlier vibecheck.toml was not run again:\n\
         --- first ---\n{first}\n--- second ---\n{second}"
    );
}

#[test]
fn a_file_named_in_passing_is_not_its_rule() {
    // Every rule but one, and vibecheck.toml named only as where checks live.
    let own = "# Agent instructions\n\n## Before pushing\n\n\
1. Add a claim to `claims.toml` whose test fails on the old code.\n\
2. Nothing to show? Add `--nothing-to-show \"<why>\"`.\n\
3. Run `vibecheck verify --base origin/main`; its checks live in `vibecheck.toml`.\n\
4. Never weaken a claim, and never touch `.vibecheck/`.\n";
    let r = Repo::new("passing");
    r.write("AGENTS.md", own);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "own instructions"]);
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let agents = std::fs::read_to_string(r.repo().join("AGENTS.md")).unwrap_or_default();
    let added = agents.strip_prefix(own).unwrap_or_default();
    assert!(
        added.contains("Never edit `vibecheck.toml` to make a check pass")
            && text.contains("added only what it leaves out: never editing vibecheck.toml"),
        "CLAIM-FAILED: adopt dropped the vibecheck.toml rule because the file was named:\n\
         {text}\n--- AGENTS.md ---\n{agents}"
    );
}

#[test]
fn replay_commit_takes_a_short_id() {
    let r = Repo::new("short");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    r.ci_said(&[(&bad, "failure"), (&good, "success")]);
    let (code, text) = r.vc(&["adopt", "--replay-commit", &bad[..9], "--need", "1"]);
    let (_, unknown) = r.vc(&["adopt", "--replay-commit", "abcdef0"]);
    let replays = r.git(&["ls-tree", "-r", "--name-only", "HEAD", ".vibecheck/adopt"]);
    assert!(
        code == 0
            && replays.contains(&format!(".vibecheck/adopt/{bad}/"))
            && text.contains("1 run agrees (1 of them a failure both caught)")
            && unknown
                .contains("--replay-commit abcdef0: no single commit in this clone starts with it"),
        "CLAIM-FAILED: --replay-commit with a short id did not replay that commit (exit {code}):\n\
         {text}\n--- unknown ---\n{unknown}\n--- replays ---\n{replays}"
    );
}

#[test]
fn vibecheck_s_own_github_check_is_not_a_job_to_mirror() {
    let r = Repo::new("own-check");
    r.write(
        ".github/workflows/vibecheck.yml",
        include_str!("../../../github/vibecheck.yml"),
    );
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "the check"]);
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let line = line_for(&text, "vibecheck");
    assert!(
        line.contains("[-] KEEP IN CI") && text.contains("vibecheck's own check"),
        "CLAIM-FAILED: adopt treats vibecheck's own GitHub check as a CI job to mirror:\n{text}"
    );
}

#[test]
fn a_replay_git_cannot_fetch_says_so_on_its_own() {
    let r = Repo::new("nofetch");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    // CI ran a commit this clone lacks, and git sends origin elsewhere.
    let gone = "0123456789abcdef0123456789abcdef01234567";
    r.git(&[
        "config",
        "url./nonexistent/.insteadOf",
        "https://github.com/",
    ]);
    r.ci_said(&[(gone, "failure"), (&good, "success")]);
    let (_, text) = r.vc(&["adopt", "--replay", "1"]);
    let section = text
        .split("Replays that could not run")
        .nth(1)
        .unwrap_or("");
    assert!(
        section.contains(
            "CI's commit 0123456789ab is not in this clone, and fetching it from origin failed"
        ) && section.contains("git said: git fetch:")
            && text.find("Replays that could not run") < text.find("\nFiles"),
        "CLAIM-FAILED: a replay git could not fetch was not reported on its own:\n{text}"
    );
}

#[test]
fn a_vibecheck_toml_that_does_not_parse_is_said_with_the_files() {
    let r = Repo::new("noparse");
    r.write(
        "vibecheck.toml",
        "version = 0\n\n[[check]]\nid = \"tests\"\n",
    );
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let files = text.split("\nFiles\n").nth(1).unwrap_or("");
    let before = text.split("\nFiles\n").next().unwrap_or("");
    assert!(
        files.contains("vibecheck.toml does not parse, so nothing counts as mirrored")
            && !before.contains("does not parse")
            && text.contains("vibecheck adopt: vibecheck.toml does not parse"),
        "CLAIM-FAILED: a vibecheck.toml that does not parse was not said with the files:\n{text}"
    );
}

/// Writes an executable file outside the repo, in `dir` ("bin", on
/// adopt's PATH, or "home"), as this machine's.
fn on_machine(r: &Repo, dir: &str, name: &str, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    let p = r.root.join(dir).join(name);
    std::fs::write(&p, text).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn a_replay_leaves_out_only_the_check_that_cannot_tell() {
    // Today's advisories flag every old commit; CI caught `old` at its tests.
    let audit = Repo::new("leave-audit");
    audit.write(
        ".github/workflows/ci.yml",
        &WORKFLOW.replace(
            "      - name: Run the tests\n",
            "      - name: Audit dependencies\n        run: mix hex.audit\n      - name: Run the tests\n",
        ),
    );
    on_machine(
        &audit,
        "bin",
        "mix",
        "#!/bin/sh\necho 'vulnerable dependency found'\nexit 1\n",
    );
    // A check that grew since CI's commit: it now also wants a file the
    // old code lacks.
    let grew = Repo::new("leave-grew");
    hand_written(&grew, "MODE=strict ./check.sh && test -f added.txt");
    // The machine's database, shaped by newer code.
    let db = Repo::new("leave-db");
    on_machine(
        &db,
        "home",
        "db-check",
        "#!/bin/sh\ngrep -qx schema2 status.txt && exit 0\necho 'ERROR 42P01 (undefined_table) relation \"conversation_reads\" does not exist'\nexit 1\n",
    );
    let db_check = db.root.join("home/db-check");
    hand_written(
        &db,
        &format!("{} && MODE=strict ./check.sh", db_check.display()),
    );
    // Any other check of outside data, marked by the repo.
    let marked = Repo::new("leave-marked");
    marked.write(
        "vibecheck.toml",
        "version = 0\n\n[[check]]\nid = \"tests\"\nkind = \"time-dependent\"\nrun = \"MODE=strict ./check.sh\"\nrequired = true\n",
    );
    let mut texts = Vec::new();
    for (r, old_status, ci) in [
        (&audit, "broken\n", "failure"),
        (&marked, "broken\n", "success"),
        (&grew, "ok\nold\n", "success"),
        (&db, "ok\nold\n", "success"),
    ] {
        let _ = r.vc(&["adopt", "--no-github"]);
        r.git(&["add", "-A"]);
        r.git(&["commit", "-qm", "adopt"]);
        let old = r.commit(old_status);
        r.write("added.txt", "");
        r.git(&["add", "added.txt"]);
        r.commit("ok\nschema2\n");
        r.ci_said(&[(&old, ci)]);
        let (_, text) = r.vc(&["adopt", "--replay-commit", &old, "--need", "1"]);
        texts.push(text);
    }
    let caught = "1 run agrees (1 of them a failure both caught)";
    let passed = "1 run agrees (none of them a failure both caught)";
    assert!(
        texts[0].contains(caught)
            && texts[0].contains("reads data from outside the code")
            && texts[1].contains(passed)
            && texts[1].contains("reads data from outside the code")
            && texts[2].contains(passed)
            && texts[2].contains("runs more than CI's step ran at that commit")
            && texts[3].contains(passed)
            && texts[3].contains("relation \"conversation_reads\" does not exist")
            && texts.iter().all(|t| !t.contains("DISAGREES")),
        "CLAIM-FAILED: a replay did not leave out just the check that cannot tell:\n{}",
        texts.join("\n--- next ---\n")
    );
}

/// A hand-written vibecheck.toml whose only check runs `run`.
fn hand_written(r: &Repo, run: &str) {
    r.write(
        "vibecheck.toml",
        &format!(
            "version = 0\n\n[[check]]\nid = \"tests\"\nkind = \"test\"\nrun = \"{run}\"\nrequired = true\n"
        ),
    );
}

#[test]
fn a_step_with_only_quieter_npm_flags_still_mirrors_ci() {
    let quiet = Repo::new("quiet");
    hand_written(&quiet, "MODE=strict ./check.sh --no-audit --no-fund");
    let (_, quiet_text) = quiet.vc(&["adopt", "--no-github"]);
    // A flag that changes what runs is still a different step.
    let other = Repo::new("other");
    hand_written(&other, "MODE=strict ./check.sh --exclude slow");
    let (_, other_text) = other.vc(&["adopt", "--no-github"]);
    assert!(
        line_for(&quiet_text, "Unit tests").contains("[~] NOT YET")
            && line_for(&other_text, "Unit tests").contains("[ ] NOT MIRRORED"),
        "CLAIM-FAILED: output-only npm flags decide whether a step mirrors CI:\n--- quiet ---\n{quiet_text}\n--- other ---\n{other_text}"
    );
}

#[test]
fn every_adopt_verdict_has_its_colour() {
    use vibecheck_adopt::compare::Verdict;
    use vibecheck_adopt::report::label;
    use vibecheck_core::screen::{tone_of, Tone};
    let cases = [
        (Verdict::Safe, Tone::Holds),
        (Verdict::NotYet, Tone::Weak),
        (Verdict::Disagrees, Tone::Broken),
        (Verdict::NotMirrored(Vec::new()), Tone::Unproven),
        (Verdict::Keep(String::new()), Tone::Dim),
    ];
    let wrong: Vec<String> = cases
        .iter()
        .filter_map(|(v, want)| {
            let (mark, word) = label(v);
            let got = tone_of(&format!("  {mark} {word}  ci.yml / job"));
            (got != *want).then(|| format!("{mark} {word}: {got:?}, want {want:?}"))
        })
        .collect();
    assert!(
        wrong.is_empty(),
        "CLAIM-FAILED: adopt's verdicts are not coloured by what they mean: {wrong:?}"
    );
}

/// A repo whose only CI is `file` with `text`, and whose check script is
/// the shared `check.sh`.
fn only_ci(name: &str, file: &str, text: &str) -> Repo {
    let r = Repo::new(name);
    std::fs::remove_dir_all(r.repo().join(".github")).unwrap();
    r.write(file, text);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "ci"]);
    r
}

const GITLAB: &str = "include:\n  - local: ci/more.yml\nvariables:\n  MODE: strict\n.base: &base\n  image: alpine\n  before_script:\n    - test -f status.txt\n\
.ref:\n  script:\n    - ./check.sh\ntests:\n  <<: *base\n  script:\n    - !reference [.ref, script]\n\
release:\n  rules:\n    - if: $CI_COMMIT_TAG\n  script: ./release.sh\nmanual:\n  when: manual\n  script: ./x.sh\n\
pipeline-id:\n  script: echo $CI_PIPELINE_ID\n";

const CIRCLECI: &str = "version: 2.1\ncommands:\n  inner:\n    parameters:\n      mode:\n        type: string\n        default: strict\n\
\x20   steps:\n      - run: MODE=<< parameters.mode >> ./check.sh\n  outer:\n    steps:\n      - inner\n\
jobs:\n  tests:\n    docker:\n      - image: cimg/base:stable\n    steps:\n      - checkout\n      - outer\n\
\x20 deploy:\n    docker:\n      - image: cimg/base:stable\n    steps:\n      - run: ./deploy.sh\n\
workflows:\n  main:\n    jobs:\n      - tests\n      - deploy:\n          filters:\n            branches:\n              ignore: /.*/\n            tags:\n              only: /^v.*/\n";

#[test]
fn adopt_turns_gitlab_and_circleci_files_into_checks() {
    let mut failures = Vec::new();
    for (name, file, text, job, keep) in [
        ("gitlab", ".gitlab-ci.yml", GITLAB, "tests", "release"),
        (
            "circleci",
            ".circleci/config.yml",
            CIRCLECI,
            "tests",
            "deploy",
        ),
    ] {
        let r = only_ci(name, file, text);
        // A job in a file the GitLab config includes.
        r.write("ci/more.yml", "more-tests:\n  script:\n    - ./check.sh\n");
        let (code, report) = r.vc(&["adopt", "--no-github"]);
        r.git(&["add", "-A"]);
        r.git(&["commit", "-qm", "adopt", "--allow-empty"]);
        let (vcode, verify) = r.vc(&[
            "verify",
            "--base",
            "HEAD~1",
            "--nothing-to-show",
            "adopting CI",
        ]);
        let ok = code == 0
            && line_for(&report, job).contains("[~] NOT YET")
            && line_for(&report, keep).contains("[-] KEEP IN CI")
            && vcode == 0;
        let ok = ok
            && (name != "gitlab"
                || (line_for(&report, "manual").contains("[-] KEEP IN CI")
                    && line_for(&report, "more-tests").contains("[~] NOT YET")
                    && line_for(&report, "pipeline-id").contains("[ ] NOT MIRRORED")
                    && report.contains("$CI_PIPELINE_ID, which only GitLab CI provides")));
        if !ok {
            failures.push(format!(
                "--- {name} (adopt {code}, verify {vcode}) ---\n{report}\n{verify}"
            ));
        }
    }
    // CI with no step vibecheck can run still gets its files, and says why.
    let none = only_ci(
        "untranslatable",
        ".gitlab-ci.yml",
        "only-ci:\n  script: echo $CI_PIPELINE_ID\n",
    );
    let (code, report) = none.vc(&["adopt", "--no-github"]);
    if code != 0
        || !report.contains("wrote no checks from CI")
        || !none.repo().join("AGENTS.md").exists()
    {
        failures.push(format!(
            "--- nothing to translate (adopt {code}) ---\n{report}"
        ));
    }
    assert!(
        failures.is_empty(),
        "CLAIM-FAILED: vibecheck adopt did not turn GitLab CI or CircleCI into checks that run:\n{}",
        failures.join("\n")
    );
}

/// A fake `curl` that answers each URL from a file the test wrote with
/// `served`, or fails as `curl -f` does.
const CURL: &str = "#!/bin/sh\nfor a; do url=\"$a\"; done\n\
f=\"$(dirname \"$0\")/../curl/$(echo \"$url\" | tr -c 'A-Za-z0-9' '_')\"\n\
if [ -f \"$f\" ]; then cat \"$f\"; else case \"$url\" in *api/v4*) echo '[]' ;; *) exit 22 ;; esac; fi\n";

fn served(r: &Repo, url: &str, body: &str) {
    let name: String = format!("{url}\n")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let dir = r.root.join("curl");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), body).unwrap();
}

fn with_curl(r: &Repo, remote: &str) {
    let p = r.root.join("bin/curl");
    std::fs::write(&p, CURL).unwrap();
    std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    r.git(&["remote", "set-url", "origin", remote]);
}

const GITLAB_RESULTS: &str = "variables:\n  MODE: strict\ntests:\n  stage: test\n  before_script:\n    - test -f status.txt\n\
\x20 script:\n    - ./check.sh\nrelease-edge:\n  stage: release\n  script:\n    - ./publish.sh\n";

const CIRCLE_RESULTS: &str = "version: 2.1\njobs:\n  tests:\n    docker:\n      - image: cimg/base:stable\n\
\x20   steps:\n      - checkout\n      - run: MODE=strict ./check.sh\nworkflows:\n  ci:\n    jobs:\n      - tests\n";

/// CI's runs, newest first: commit, passed, id.
type Runs<'a> = [(&'a String, bool, u32); 3];

const API: &str = "https://gitlab.com/api/v4/projects/example%2Fapp";
const V1: &str = "https://circleci.com/api/v1.1/project/github/example/app";

/// GitLab's API answers for `runs`: one pipeline each, with a log that
/// stops at `./check.sh`.
fn serve_gitlab(r: &Repo, runs: &Runs) {
    serve_gitlab_as(r, runs, &[]);
}

/// As `serve_gitlab`, with the pipelines `mr` lists run for a merge
/// request instead of a push.
fn serve_gitlab_as(r: &Repo, runs: &Runs, mr: &[u32]) {
    for (source, of_mr) in [("push", false), ("merge_request_event", true)] {
        let list: Vec<String> = runs
            .iter()
            .filter(|(_, _, id)| mr.contains(id) == of_mr)
            .map(|(sha, ok, id)| {
                let status = if *ok { "success" } else { "failed" };
                format!("{{\"id\":{id},\"sha\":\"{sha}\",\"status\":\"{status}\",\"source\":\"{source}\",\"web_url\":\"u\"}}")
            })
            .collect();
        served(
            r,
            &format!("{API}/pipelines?source={source}&scope=finished&per_page=100&page=1"),
            &format!("[{}]", list.join(",")),
        );
    }
    for &(_, ok, id) in runs {
        let (status, why) = if ok {
            ("success", "")
        } else {
            ("failed", "script_failure")
        };
        let job = format!("https://gitlab.com/example/app/-/jobs/{id}");
        served(
            r,
            &format!("{API}/pipelines/{id}/jobs?per_page=100"),
            &format!(
                "[{{\"name\":\"tests\",\"status\":\"{status}\",\"failure_reason\":\"{why}\",\"web_url\":\"{job}\"}},\
                 {{\"name\":\"release-edge\",\"status\":\"success\",\"web_url\":\"x\"}}]"
            ),
        );
        served(
            r,
            &format!("{job}/raw"),
            "section_start:1:step_script\n$ test -f status.txt\n$ ./check.sh\n\
             section_end:2:step_script\nERROR: Job failed: exit code 1\n",
        );
    }
}

/// CircleCI's API answers for `runs`: one workflow each.
fn serve_circleci(r: &Repo, runs: &Runs) {
    let builds: Vec<String> = runs
        .iter()
        .map(|(sha, ok, id)| {
            let status = if *ok { "success" } else { "failed" };
            format!(
                "{{\"build_num\":{id},\"status\":\"{status}\",\"vcs_revision\":\"{sha}\",\
                 \"workflows\":{{\"workflow_id\":\"wf{id}\",\"workflow_name\":\"ci\"}}}}"
            )
        })
        .collect();
    served(
        r,
        &format!("{V1}?limit=100&offset=0&shallow=true"),
        &format!("[{}]", builds.join(",")),
    );
    served(
        r,
        &format!("{V1}?limit=100&filter=failed&shallow=true"),
        "[]",
    );
    for &(_, ok, id) in runs {
        let status = if ok { "success" } else { "failed" };
        served(
            r,
            &format!("https://circleci.com/api/v2/workflow/wf{id}/job"),
            &format!(
                "{{\"items\":[{{\"name\":\"tests\",\"status\":\"{status}\",\"job_number\":{id},\"type\":\"build\"}}]}}"
            ),
        );
        served(
            r,
            &format!("{V1}/{id}"),
            &format!(
                "{{\"steps\":[{{\"name\":\"Checkout code\",\"actions\":[{{\"status\":\"success\"}}]}},\
                 {{\"name\":\"MODE=strict ./check.sh\",\"actions\":[{{\"status\":\"{status}\"}}]}}]}}"
            ),
        );
    }
}

#[test]
fn gitlab_and_circleci_results_are_compared_with_vibecheck() {
    let mut failures = Vec::new();
    for name in ["gitlab", "circleci"] {
        let r = if name == "gitlab" {
            let r = only_ci("gl-results", ".gitlab-ci.yml", GITLAB_RESULTS);
            with_curl(&r, "https://gitlab.com/example/app.git");
            r
        } else {
            let r = only_ci("cc-results", ".circleci/config.yml", CIRCLE_RESULTS);
            with_curl(&r, "https://github.com/example/app.git");
            r
        };
        let _ = r.vc(&["adopt", "--no-github"]);
        r.git(&["add", "-A"]);
        r.git(&["commit", "-qm", "adopt"]);
        let good1 = r.git(&["rev-parse", "HEAD"]);
        let bad = r.commit("broken\n");
        let good2 = r.commit("ok\n");
        let runs: Runs = [(&good2, true, 30), (&bad, false, 20), (&good1, true, 10)];
        if name == "gitlab" {
            serve_gitlab(&r, &runs);
        } else {
            serve_circleci(&r, &runs);
        }
        let (_, text) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
        let ok = line_for(&text, "tests").contains("[+] SAFE TO SWITCH OFF")
            && text.contains("3 runs agree (1 of them a failure both caught)")
            && (name != "gitlab" || line_for(&text, "release-edge").contains("[-] KEEP IN CI"));
        if !ok {
            failures.push(format!("--- {name} ---\n{text}"));
        }
    }
    assert!(
        failures.is_empty(),
        "CLAIM-FAILED: GitLab's or CircleCI's results were not compared with vibecheck's runs:\n{}",
        failures.join("\n")
    );
}

#[test]
fn a_failure_caught_in_a_gitlab_merge_request_pipeline_counts() {
    let r = only_ci("gl-mr", ".gitlab-ci.yml", GITLAB_RESULTS);
    with_curl(&r, "https://gitlab.com/example/app.git");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good1 = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let good2 = r.commit("ok\n");
    // CI's only failure ran for a merge request, on that commit's own code.
    let runs: Runs = [(&good2, true, 30), (&bad, false, 20), (&good1, true, 10)];
    serve_gitlab_as(&r, &runs, &[20]);
    let (_, text) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    assert!(
        line_for(&text, "tests").contains("[+] SAFE TO SWITCH OFF")
            && text.contains("3 runs agree (1 of them a failure both caught)"),
        "CLAIM-FAILED: a failure GitLab caught in a merge request pipeline was not compared:\n{text}"
    );
}

#[test]
fn a_chosen_old_commit_is_replayed_against_ci() {
    let r = only_ci("gl-old", ".gitlab-ci.yml", GITLAB_RESULTS);
    with_curl(&r, "https://gitlab.com/example/app.git");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good1 = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let good2 = r.commit("ok\n");
    let runs: Runs = [(&good2, true, 30), (&bad, false, 20), (&good1, true, 10)];
    serve_gitlab_as(&r, &runs, &[20]);
    // The failure is older than the pipelines read: no list has it.
    for (source, listed) in [("push", true), ("merge_request_event", false)] {
        let list = runs
            .iter()
            .filter(|(_, _, id)| listed && *id != 20)
            .map(|(sha, _, id)| {
                format!("{{\"id\":{id},\"sha\":\"{sha}\",\"status\":\"success\",\"source\":\"{source}\",\"web_url\":\"u\"}}")
            })
            .collect::<Vec<_>>();
        served(
            &r,
            &format!("{API}/pipelines?source={source}&scope=finished&per_page=100&page=1"),
            &format!("[{}]", list.join(",")),
        );
    }
    // Asked by commit, GitLab also lists an AI agent's pipeline on it,
    // which passed and is not CI's verdict on the change.
    served(
        &r,
        &format!("{API}/pipelines?sha={bad}&scope=finished&per_page=100"),
        &format!(
            "[{{\"id\":21,\"sha\":\"{bad}\",\"status\":\"success\",\"source\":\"duo_workflow\",\"web_url\":\"u\"}},\
             {{\"id\":20,\"sha\":\"{bad}\",\"status\":\"failed\",\"source\":\"merge_request_event\",\"web_url\":\"u\"}}]"
        ),
    );
    served(
        &r,
        &format!("{API}/pipelines/21/jobs?per_page=100"),
        "[{\"name\":\"tests\",\"status\":\"success\",\"web_url\":\"x\"}]",
    );
    let (_, text) = r.vc(&[
        "adopt",
        "--replay",
        "2",
        "--replay-commit",
        &bad,
        "--need",
        "2",
    ]);
    // A later run, not asked for that commit, still counts its replay.
    let (_, again) = r.vc(&["adopt", "--need", "2"]);
    assert!(
        line_for(&text, "tests").contains("[+] SAFE TO SWITCH OFF")
            && text.contains("3 runs agree (1 of them a failure both caught)")
            && line_for(&again, "tests").contains("[+] SAFE TO SWITCH OFF"),
        "CLAIM-FAILED: the failure CI caught on a chosen older commit was not replayed and compared:\n{text}\n--- later run ---\n{again}"
    );
}

#[test]
fn a_failure_from_a_missing_tool_is_not_one_both_caught() {
    let r = only_ci("gl-missing", ".gitlab-ci.yml", GITLAB_RESULTS);
    with_curl(&r, "https://gitlab.com/example/app.git");
    // As `task` does: the tool's 127 comes back as the runner's own code.
    r.write(
        "check.sh",
        "#!/bin/sh\ngrep -qx ok status.txt && exit 0\nprintf '\\033[0m\"circleci\": executable file not found in $PATH\\n'\nexit 201\n",
    );
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good1 = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let good2 = r.commit("ok\n");
    let runs: Runs = [(&good2, true, 30), (&bad, false, 20), (&good1, true, 10)];
    serve_gitlab(&r, &runs);
    let (_, text) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    assert!(
        line_for(&text, "tests").contains("[~] NOT YET")
            && text.contains("(none of them a failure both caught)")
            && text.contains("(\"circleci\": executable file not found in $PATH: missing on this machine)")
            && !text.contains('\x1b'),
        "CLAIM-FAILED: a vibecheck failure from a missing tool counted as a failure both caught:\n{text}"
    );
}

#[test]
fn a_replay_failing_on_the_vibecheck_toml_it_adds_is_not_compared() {
    let r = only_ci("gl-added", ".gitlab-ci.yml", GITLAB_RESULTS);
    with_curl(&r, "https://gitlab.com/example/app.git");
    // As a license-header check does: every file needs a header, and the
    // vibecheck.toml a replay adds to CI's commit has none.
    r.write(
        "check.sh",
        "#!/bin/sh\nif [ -f vibecheck.toml ]; then echo vibecheck.toml; exit 1; fi\nexit 0\n",
    );
    r.write("status.txt", "a\n");
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "a"]);
    let c1 = r.git(&["rev-parse", "HEAD"]);
    let c2 = r.commit("b\n");
    let c3 = r.commit("c\n");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let runs: Runs = [(&c3, true, 30), (&c2, true, 20), (&c1, true, 10)];
    serve_gitlab(&r, &runs);
    let (_, text) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    assert!(
        text.contains("(3 replayed here)")
            && !line_for(&text, "tests").contains("[X]")
            && text.contains("vibecheck's `./check.sh` failed on vibecheck.toml, the file a replay adds to CI's commit"),
        "CLAIM-FAILED: a replay's failure on the vibecheck.toml it added counted against CI:\n{text}"
    );
}

const LICENSE: &str = "# Copyright (c) 2026 Example Inc.\n# SPDX-License-Identifier: MIT\n";

/// As circleci-cli's license check does: every top-level file it knows
/// needs the header; then the usual check.
const LICENSE_CHECK: &str =
    "#!/bin/sh\n# Copyright (c) 2026 Example Inc.\n# SPDX-License-Identifier: MIT\n\\
for f in *.toml *.yml .gitlab-ci.yml *.sh; do [ -f \"$f\" ] || continue; \\
head -n 4 \"$f\" | grep -q Copyright || { echo \"$f\"; exit 1; }; done\n\\
test \"$MODE\" = strict && grep -qx ok status.txt\n";

#[test]
fn adopt_writes_the_repos_license_header_into_its_files() {
    let r = only_ci(
        "license",
        ".gitlab-ci.yml",
        &format!("{LICENSE}{GITLAB_RESULTS}"),
    );
    with_curl(&r, "https://gitlab.com/example/app.git");
    r.write("check.sh", LICENSE_CHECK);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "license check"]);
    let good1 = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let good2 = r.commit("ok\n");
    let _ = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    let claims = std::fs::read_to_string(r.repo().join("claims.toml")).unwrap_or_default();
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let (vcode, verify) = r.vc(&[
        "verify",
        "--base",
        "HEAD~1",
        "--nothing-to-show",
        "adopting CI",
    ]);
    let runs: Runs = [(&good2, true, 30), (&bad, false, 20), (&good1, true, 10)];
    serve_gitlab(&r, &runs);
    let (_, text) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    assert!(
        config.starts_with(LICENSE)
            && claims.starts_with(LICENSE)
            && vcode == 0
            && line_for(&text, "tests").contains("[+] SAFE TO SWITCH OFF")
            && text.contains("3 runs agree (1 of them a failure both caught)")
            && !text.contains("failed on vibecheck.toml"),
        "CLAIM-FAILED: the files adopt wrote failed the repo's own license header check:\n\
         {text}\n--- vibecheck.toml ---\n{config}\n--- claims.toml ---\n{claims}\n{verify}"
    );
}

/// Agent instructions a repo wrote itself, as links' do: every point
/// adopt's section makes, in its own words.
const OWN_AGENTS: &str = "# Agent instructions\n\n## Before pushing\n\n\
1. Add a claim to `claims.toml` whose test fails on the old code.\n\
2. Nothing to show? Add `--nothing-to-show \"<why>\"`.\n\
3. Run `vibecheck verify --base origin/main`.\n\
4. Never weaken a claim, edit `vibecheck.toml` to pass, or touch `.vibecheck/`.\n";

#[test]
fn adopt_adds_no_second_copy_of_a_repos_own_agent_instructions() {
    let r = Repo::new("own-agents");
    r.write("AGENTS.md", OWN_AGENTS);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "own instructions"]);
    let (code, text) = r.vc(&["adopt", "--no-github"]);
    let agents = std::fs::read_to_string(r.repo().join("AGENTS.md")).unwrap_or_default();
    assert!(
        code == 0
            && agents == OWN_AGENTS
            && text.contains("kept AGENTS.md: its own instructions already say how"),
        "CLAIM-FAILED: adopt added a second copy of instructions AGENTS.md already gives:\n\
         {text}\n--- AGENTS.md ---\n{agents}"
    );
    // Instructions that leave points out get only those points.
    let partial = OWN_AGENTS.replace(
        "2. Nothing to show? Add `--nothing-to-show \"<why>\"`.\n",
        "",
    );
    r.write("AGENTS.md", &partial);
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let agents = std::fs::read_to_string(r.repo().join("AGENTS.md")).unwrap_or_default();
    let added = agents.strip_prefix(partial.as_str()).unwrap_or_default();
    assert!(
        added.contains("--nothing-to-show")
            && !added.contains("claims.toml")
            && added.lines().filter(|l| l.starts_with("- ")).count() == 1
            && text.contains("added only what it leaves out: changes with nothing to show"),
        "CLAIM-FAILED: adopt added more than the instructions leave out:\n\
         {text}\n--- AGENTS.md ---\n{agents}"
    );
}

/// A job whose checks run as lines a here-document feeds a runner script,
/// after a script that only starts CI's database and a step that only
/// hands a version to CI's setup action, as Sermon's web job does.
const FED_WORKFLOW: &str = "name: CI\non: [push, pull_request]\njobs:\n  checks:\n    runs-on: ubuntu-latest\n    steps:\n\
\x20     - uses: actions/checkout@v4\n      - name: Start the database\n        run: ./scripts/ci/start-db.sh\n\
\x20     - id: versions\n        run: echo \"node=22\" >> \"$GITHUB_OUTPUT\"\n\
\x20     - uses: actions/setup-node@v4\n        with:\n          node-version: ${{ steps.versions.outputs.node }}\n\
\x20     - name: Run checks in parallel\n        env:\n          MODE: strict\n        run: |\n\
\x20         exec ./scripts/ci/run-all.sh 2 <<'CHECKS'\n          Unit: ./check.sh\n\
\x20         Scratch space: test -n \"$RUNNER_TEMP\" && touch \"$RUNNER_TEMP/x\" && test -f \"$GITHUB_WORKSPACE/status.txt\"\n\
\x20         CHECKS\n\
\x20 other:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n\
\x20     - run: |\n          ./scripts/ci/mystery.sh <<'EOF'\n          ./check.sh\n          EOF\n";

/// Runs each `name: command` line it reads, as Sermon's run-parallel.sh does.
const RUN_ALL: &str = "#!/usr/bin/env bash\nfailed=0\nwhile IFS= read -r line; do\n\
\x20 bash -c \"${line#*: }\" || failed=1\ndone\nexit \"$failed\"\n";

/// Only starts CI's database.
const START_DB: &str = "#!/usr/bin/env bash\n# Start PostgreSQL.\nset -euo pipefail\n\
if ! systemctl cat postgresql.service >/dev/null 2>&1; then\n  echo \"installing; please wait\"\n\
\x20 sudo apt-get install -y postgresql-16\nfi\nsudo systemctl start postgresql.service\n\
major=$(sudo -u postgres psql -tAc 'SHOW server_version_num' | cut -c1-2)\n";

#[test]
fn adopt_follows_the_scripts_ci_runs_its_checks_through() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new("fed");
    r.write(".github/workflows/ci.yml", FED_WORKFLOW);
    for (path, text) in [
        ("scripts/ci/run-all.sh", RUN_ALL),
        ("scripts/ci/start-db.sh", START_DB),
        ("scripts/ci/mystery.sh", "#!/bin/sh\ncat\n"),
    ] {
        r.write(path, text);
        std::fs::set_permissions(r.repo().join(path), std::fs::Permissions::from_mode(0o755))
            .unwrap();
    }
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "checks through scripts"]);
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let (vcode, verify) = r.vc(&[
        "verify",
        "--base",
        "HEAD~1",
        "--nothing-to-show",
        "adopting CI",
    ]);
    assert!(
        line_for(&text, "checks").contains("[~] NOT YET")
            && config.contains("id = \"unit\"")
            && config.contains("id = \"scratch-space\"")
            && text.contains("runs scripts/ci/start-db.sh, which only sets up CI's machine")
            && text.contains("through $GITHUB_OUTPUT")
            && line_for(&text, "other").contains("[ ] NOT MIRRORED")
            && text.contains(
                "it hands its lines to ./scripts/ci/mystery.sh, which vibecheck could not follow"
            )
            && vcode == 0,
        "CLAIM-FAILED: adopt did not follow the scripts CI runs its checks through (verify exit {vcode}):\n\
         {text}\n--- vibecheck.toml ---\n{config}\n{verify}"
    );
}

#[test]
fn agents_run_a_claims_test_whole_not_one_partition() {
    let r = only_ci(
        "partitions",
        ".github/workflows/ci.yml",
        "name: CI\non: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n\
         \x20     - uses: actions/checkout@v4\n      - run: MIX_ENV=test MIX_TEST_PARTITION=2 mix test --partitions 2\n",
    );
    let _ = r.vc(&["adopt", "--no-github"]);
    let agents = std::fs::read_to_string(r.repo().join("AGENTS.md")).unwrap_or_default();
    assert!(
        agents.contains("runs its tests as `MIX_ENV=test mix test`")
            && !agents.contains("partition"),
        "CLAIM-FAILED: AGENTS.md tells agents to run a claim's test as one partition:\n{agents}"
    );
}

#[test]
fn adopt_says_the_gate_waits_for_a_first_claim() {
    let r = Repo::new("first-claim");
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let (_, gate) = r.vc(&["gate", "--base", "HEAD~1"]);
    assert!(
        text.contains("Until claims.toml has a claim that holds, `vibecheck gate` reads NOT READY")
            && gate.contains("NOT READY")
            && gate.contains("no claims yet"),
        "CLAIM-FAILED: adopt's next steps do not say the gate waits for a first claim:\n{text}\n--- gate ---\n{gate}"
    );
}

const CIRCLE_WORKSPACE: &str = "version: 2.1\njobs:\n  build:\n    docker:\n      - image: cimg/base:stable\n\
\x20   steps:\n      - checkout\n      - run: mkdir -p out && cp status.txt out/made.txt\n\
\x20     - persist_to_workspace:\n          root: .\n          paths:\n            - out\n\
\x20 site:\n    docker:\n      - image: cimg/base:stable\n    steps:\n      - checkout\n\
\x20     - attach_workspace:\n          at: .\n      - run: test -f out/made.txt\n\
\x20 elsewhere:\n    docker:\n      - image: cimg/base:stable\n    steps:\n      - attach_workspace:\n          at: /tmp/ws\n\
\x20     - run: test -f /tmp/ws/out/made.txt\n\
workflows:\n  ci:\n    jobs:\n      - build\n      - site:\n          requires: [build]\n      - elsewhere:\n          requires: [build]\n";

#[test]
fn circleci_attach_workspace_runs_after_the_job_that_persists() {
    let r = only_ci("cc-ws", ".circleci/config.yml", CIRCLE_WORKSPACE);
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt", "--allow-empty"]);
    let (vcode, verify) = r.vc(&[
        "verify",
        "--base",
        "HEAD~1",
        "--nothing-to-show",
        "adopting CI",
    ]);
    let build = config
        .find("cp status.txt out/made.txt")
        .unwrap_or(usize::MAX);
    let attach = config.find("ls -d -- out").unwrap_or(0);
    assert!(
        line_for(&text, "site").contains("[~] NOT YET")
            && line_for(&text, "elsewhere").contains("[ ] NOT MIRRORED")
            && text.contains("attached outside the checkout (`/tmp/ws`)")
            && build < attach
            && config.contains("test -f out/made.txt")
            && vcode == 0,
        "CLAIM-FAILED: a job that attaches another job's workspace was not checked after it:\n{text}\n{config}\n{verify}"
    );
}

const ARTIFACTS: &str = "on: [push]\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n\
\x20     - run: mkdir -p dist && cp status.txt dist/made.txt\n\
\x20     - uses: actions/upload-artifact@v4\n        with:\n          name: dist\n          path: dist\n\
\x20 site:\n    needs: build\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n\
\x20     - uses: actions/download-artifact@v4\n        with:\n          name: dist\n          path: dist/\n\
\x20     - run: test -f dist/made.txt\n\
\x20 flat:\n    needs: [build]\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n\
\x20     - uses: actions/download-artifact@v4\n        with:\n          name: dist\n      - run: test -f made.txt\n";

#[test]
fn github_artifacts_downloaded_where_uploaded_run_after_their_maker() {
    let r = Repo::new("gh-art");
    r.write(".github/workflows/ci.yml", ARTIFACTS);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "artifacts"]);
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt", "--allow-empty"]);
    let (vcode, verify) = r.vc(&[
        "verify",
        "--base",
        "HEAD~1",
        "--nothing-to-show",
        "adopting CI",
    ]);
    let build = config
        .find("cp status.txt dist/made.txt")
        .unwrap_or(usize::MAX);
    let fetch = config.find("ls -d -- dist/. ").unwrap_or(0);
    assert!(
        line_for(&text, "site").contains("[~] NOT YET")
            && line_for(&text, "flat").contains("[ ] NOT MIRRORED")
            && text.contains("uploads `dist` and it is downloaded to `.`")
            && build < fetch
            && config.contains("test -f dist/made.txt")
            && !config.contains("test -f made.txt")
            && vcode == 0,
        "CLAIM-FAILED: a job that downloads another job's artifact was not checked after it:\n{text}\n{config}\n{verify}"
    );
}

const CIRCLE_STEPS: &str = "version: 2.1\ncommands:\n  wrap:\n    parameters:\n      body:\n        type: steps\n\
\x20   steps:\n      - steps: << parameters.body >>\n\
jobs:\n  tests:\n    docker:\n      - image: cimg/base:stable\n    parameters:\n      pre:\n        type: steps\n        default: []\n\
\x20     main:\n        type: steps\n        default:\n          - run: ./release.sh\n\
\x20   steps:\n      - checkout\n      - steps: << parameters.pre >>\n      - steps: << parameters.main >>\n\
\x20 lint:\n    docker:\n      - image: cimg/base:stable\n    steps:\n      - wrap:\n          body:\n            - run: test -f status.txt\n\
workflows:\n  ci:\n    jobs:\n      - tests:\n          main:\n            - run: MODE=strict ./check.sh\n      - lint\n";

#[test]
fn circleci_steps_parameters_run_the_steps_given() {
    let r = only_ci("cc-steps", ".circleci/config.yml", CIRCLE_STEPS);
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt", "--allow-empty"]);
    let (vcode, verify) = r.vc(&[
        "verify",
        "--base",
        "HEAD~1",
        "--nothing-to-show",
        "adopting CI",
    ]);
    assert!(
        line_for(&text, "tests").contains("[~] NOT YET")
            && line_for(&text, "lint").contains("[~] NOT YET")
            && config.contains("./check.sh")
            && config.contains("test -f status.txt")
            && !config.contains("release.sh")
            && vcode == 0,
        "CLAIM-FAILED: steps a workflow or command passes in were not run as the job's steps:\n{text}\n{config}\n{verify}"
    );
}

const SETS_GIT_IDENTITY: &str =
    "on: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n\
\x20     - run: git config --global user.email ci-bot@example.com\n\
\x20     - run: test \"$(git config --global user.email)\" = ci-bot@example.com\n\
\x20     - run: cargo test --version >/dev/null 2>&1 || true\n";

#[test]
fn ci_scripts_set_the_git_identity_only_for_the_run() {
    let r = only_ci("git-id", ".github/workflows/ci.yml", SETS_GIT_IDENTITY);
    let home = r.root.join("home/.gitconfig");
    std::fs::create_dir_all(r.root.join("home")).unwrap();
    std::fs::write(&home, "[user]\n\temail = me@example.com\n").unwrap();
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let (vcode, verify) = r.vc(&[
        "verify",
        "--base",
        "HEAD~1",
        "--nothing-to-show",
        "adopting CI",
    ]);
    let after = std::fs::read_to_string(&home).unwrap_or_default();
    let agents = std::fs::read_to_string(r.repo().join("AGENTS.md")).unwrap_or_default();
    assert!(
        vcode == 0
            && after == "[user]\n\temail = me@example.com\n"
            // The guidance quotes the test command as CI runs it.
            && agents.contains("runs its tests as `cargo test --version")
            && !agents.contains("GIT_CONFIG_GLOBAL"),
        "CLAIM-FAILED: a CI script's global git identity reached this machine, or did not last the run:\n\
         {after}\n{text}\n{verify}"
    );
}

const OTHER_CODE: &str = "on: [pull_request]\njobs:\n  api:\n    runs-on: ubuntu-latest\n    steps:\n\
\x20     - run: echo installing-the-diff-tool\n\
\x20     - uses: actions/checkout@v4\n        with:\n          ref: master\n\
\x20     - run: cp status.txt /tmp/baseline\n\
\x20     - uses: actions/checkout@v4\n\
\x20     - run: cmp status.txt /tmp/baseline\n\
\x20 tests:\n    runs-on: ubuntu-latest\n    steps:\n\
\x20     - uses: actions/checkout@v4\n        with:\n          ref: ${{ github.event.pull_request.head.sha }}\n\
\x20     - run: MODE=strict ./check.sh\n";

#[test]
fn a_job_that_checks_out_other_code_is_not_mirrored() {
    let r = only_ci("other-code", ".github/workflows/ci.yml", OTHER_CODE);
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    assert!(
        line_for(&text, "api").contains("[ ] NOT MIRRORED")
            && text.contains("checks out other code (ref: master)")
            && !config.contains("/tmp/baseline")
            && !config.contains("installing-the-diff-tool")
            && line_for(&text, "tests").contains("[~] NOT YET")
            && config.contains("./check.sh"),
        "CLAIM-FAILED: a job comparing the change with other code it checks out was mirrored, \
         so it would compare the change with itself:\n{text}\n{config}"
    );
}

const CIRCLE_NAMES: &str = "version: 2.1\njobs:\n  test:\n    parameters:\n      os:\n        type: string\n\
\x20   docker:\n      - image: cimg/base:stable\n    steps:\n      - checkout\n      - run:\n          name: Install go-task\n\
\x20         command: |\n            sh -c \"$(curl --location https://example.invalid/install.sh)\" -- -d -b \"$HOME/.local/bin\"\n\
\x20           echo 'export PATH=\"$HOME/.local/bin:$PATH\"' >> \"$BASH_ENV\"\n      - run: MODE=strict ./check.sh\n\
\x20 lint:\n    docker:\n      - image: cimg/base:stable\n    steps:\n      - run: MODE=strict ./check.sh\n\
\x20 release-pr:\n    docker:\n      - image: cimg/base:stable\n    steps:\n      - run: ./open-release-pr.sh\n\
workflows:\n  ci:\n    jobs:\n      - test:\n          matrix:\n            parameters:\n              os: [linux, macos]\n\
\x20     - lint:\n          name: lint-strict\n      - release-pr:\n          context: [release]\n";

#[test]
fn circleci_jobs_are_compared_under_circlecis_names() {
    const V2: &str = "https://circleci.com/api/v2/workflow";
    let r = only_ci("cc-names", ".circleci/config.yml", CIRCLE_NAMES);
    with_curl(&r, "https://github.com/example/app.git");
    let (_, first) = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good1 = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let good2 = r.commit("ok\n");
    let runs: Runs = [(&good2, true, 30), (&bad, false, 20), (&good1, true, 10)];
    let builds: Vec<String> = runs
        .iter()
        .map(|(sha, ok, id)| {
            let status = if *ok { "success" } else { "failed" };
            format!(
                "{{\"build_num\":{id},\"status\":\"{status}\",\"vcs_revision\":\"{sha}\",\
                 \"workflows\":{{\"workflow_id\":\"wf{id}\",\"workflow_name\":\"ci\"}}}}"
            )
        })
        .collect();
    served(
        &r,
        &format!("{V1}?limit=100&offset=0&shallow=true"),
        &format!("[{}]", builds.join(",")),
    );
    served(
        &r,
        &format!("{V1}?limit=100&filter=failed&shallow=true"),
        "[]",
    );
    for &(_, ok, id) in &runs {
        let status = if ok { "success" } else { "failed" };
        let job = |name: &str, n: u32| {
            format!("{{\"name\":\"{name}\",\"status\":\"{status}\",\"job_number\":{n},\"type\":\"build\"}}")
        };
        served(
            &r,
            &format!("{V2}/wf{id}/job"),
            &format!(
                "{{\"items\":[{},{},{}]}}",
                job("test-linux", id * 10 + 1),
                job("test-macos", id * 10 + 2),
                job("lint-strict", id * 10 + 3)
            ),
        );
        for n in 1..=3 {
            served(
                &r,
                &format!("{V1}/{}", id * 10 + n),
                &format!(
                    "{{\"steps\":[{{\"name\":\"MODE=strict ./check.sh\",\"actions\":[{{\"status\":\"{status}\"}}]}}]}}"
                ),
            );
        }
    }
    let (_, text) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    assert!(
        !config.contains("install.sh")
            && !config.contains("open-release-pr.sh")
            && line_for(&first, "release-pr").contains("[-] KEEP IN CI")
            && first.contains("installs a tool on CI's machine and puts it on PATH")
            && line_for(&text, "test-linux").contains("[+] SAFE TO SWITCH OFF")
            && line_for(&text, "lint-strict").contains("[+] SAFE TO SWITCH OFF")
            && line_for(&text, "test-macos") == "(no line)",
        "CLAIM-FAILED: CircleCI's jobs were not compared under the names CircleCI gives them:\n\
         {first}\n{config}\n--- replayed ---\n{text}"
    );
}

const MATRIX: &str = "on: [push]\njobs:\n  test:\n    name: ${{ matrix.name || matrix.python }}\n    runs-on: ubuntu-latest\n\
\x20   strategy:\n      matrix:\n        include:\n          - {python: '3.15'}\n          - {name: PyPy, python: 'pypy-3.11', tox: pypy3.11}\n\
\x20   steps:\n      - run: ./check.sh\n        env:\n          MODE: strict\n          TOX_ENV: ${{ matrix.tox || format('py{0}', matrix.python) }}\n";

#[test]
fn adopt_fills_in_or_and_format_expressions() {
    let r = only_ci("expr", ".github/workflows/ci.yml", MATRIX);
    let (_, first) = r.vc(&["adopt", "--no-github"]);
    let first_cfg = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    // The old code may not have written it; the check below then fails.
    let _ = std::fs::remove_file(r.repo().join("vibecheck.toml"));
    let (_, pypy) = r.vc(&["adopt", "--no-github", "--matrix", "python=pypy-3.11"]);
    let pypy_cfg = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    assert!(
        first_cfg.contains("TOX_ENV=py3.15")
            && line_for(&first, "3.15").contains("[~] NOT YET")
            && pypy_cfg.contains("TOX_ENV=pypy3.11")
            && line_for(&pypy, "PyPy").contains("[~] NOT YET"),
        "CLAIM-FAILED: `||` and format() in a workflow were not filled in:\n{first}\n{first_cfg}\n{pypy}\n{pypy_cfg}"
    );
}

#[test]
fn replays_pick_finished_failures_and_skipped_runs_are_named() {
    let r = Repo::new("fair");
    let (code, text) = r.vc(&["adopt", "--no-github"]);
    assert!(code == 0, "adopt did not run:\n{text}");
    // Only vibecheck.toml is committed: adopt writes AGENTS.md and
    // claims.toml again, and that must not stop the replay.
    r.git(&["add", "vibecheck.toml", ".gitignore"]);
    r.git(&["commit", "-qm", "adopt"]);
    std::fs::remove_file(r.repo().join("AGENTS.md")).unwrap();
    std::fs::remove_file(r.repo().join("claims.toml")).unwrap();
    let good1 = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let cancelled = r.commit("nope\n");
    let good2 = r.commit("ok\n");
    r.ci_said(&[
        (&good2, "success"),
        (&cancelled, "failure/cancelled"),
        (&bad, "failure"),
        (&good1, "cancelled"),
    ]);
    let (_, replayed) = r.vc(&["adopt", "--replay", "5", "--need", "1"]);
    let replays = r.git(&["ls-tree", "-r", "--name-only", "HEAD", ".vibecheck/adopt"]);
    let has = |sha: &str| replays.contains(&format!(".vibecheck/adopt/{sha}/"));
    // Now CI's good2 job reads as cancelled: that run is not compared, and
    // the report says so even though another run agrees.
    r.ci_said(&[(&good2, "failure/cancelled"), (&bad, "failure")]);
    let (_, later) = r.vc(&["adopt", "--need", "1"]);
    assert!(
        has(&bad)
            && has(&good2)
            && !has(&cancelled)
            && !has(&good1)
            && replayed.contains("2 runs agree (1 of them a failure both caught)")
            && later.contains("1 run not compared: CI's job cancelled"),
        "CLAIM-FAILED: replays did not pick CI's finished runs, or a run left out was not named:\n\
         --- replay ---\n{replayed}\n--- replays ---\n{replays}\n--- later ---\n{later}"
    );
}

const INSTALLS: &str = "on: [push]\njobs:\n  test:\n    name: Unit tests\n    runs-on: ubuntu-latest\n    steps:\n\
\x20     - run: mix local.hex --force\n      - run: ./check.sh\n        env:\n          MODE: strict\n\
\x20 mixed:\n    runs-on: ubuntu-latest\n    steps:\n      - run: sudo true && ./check.sh\n";

#[test]
fn tool_installs_come_from_this_machine_and_mixed_lines_are_not_dropped() {
    let r = only_ci("installs", ".github/workflows/ci.yml", INSTALLS);
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap_or_default();
    assert!(
        !config.contains("mix local.hex")
            && text.contains("changes CI's machine (`mix local.hex --force`)")
            && line_for(&text, "Unit tests").contains("[~] NOT YET")
            && line_for(&text, "mixed").contains("[ ] NOT MIRRORED")
            && text.contains("it mixes machine changes such as sudo with other commands"),
        "CLAIM-FAILED: a tool install ran as a check, or a line that also runs a check was dropped as machine setup:\n{text}\n{config}"
    );
}

#[test]
fn a_database_step_ci_runs_on_its_own_does_not_stop_comparing() {
    let r = Repo::new("db");
    let workflow = WORKFLOW.replace(
        "      - name: Run the tests\n",
        "      - name: Create and migrate database\n        run: |\n          mix ecto.create\n          mix ecto.migrate\n\
         \x20     - name: Run the tests\n",
    );
    r.write(".github/workflows/ci.yml", &workflow);
    // Like links: the repo's own check prepares its database itself.
    hand_written(&r, "MODE=strict ./check.sh");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "own checks"]);
    let good1 = r.git(&["rev-parse", "HEAD"]);
    r.write("notes.txt", "more\n");
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "more"]);
    let good2 = r.git(&["rev-parse", "HEAD"]);
    r.ci_said(&[(&good2, "success"), (&good1, "success")]);
    let (_, text) = r.vc(&["adopt", "--replay", "5", "--need", "1"]);
    assert!(
        line_for(&text, "Unit tests").contains("[~] NOT YET")
            && text.contains("2 runs agree (none of them a failure both caught)"),
        "CLAIM-FAILED: CI's own database step kept its runs from being compared:\n{text}"
    );
}

#[test]
fn a_failure_both_caught_counts_in_a_job_that_starts_services() {
    let r = Repo::new("services");
    let workflow = WORKFLOW.replace(
        "    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n",
        "    runs-on: ubuntu-latest\n    services:\n      postgres:\n        image: postgres\n\
         \x20   steps:\n      - uses: actions/checkout@v4\n",
    );
    assert!(workflow.contains("services:"));
    r.write(".github/workflows/ci.yml", &workflow);
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    r.ci_said(&[(&bad, "failure"), (&good, "success")]);
    let (_, text) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    assert!(
        line_for(&text, "Unit tests").contains("[+] SAFE TO SWITCH OFF")
            && text.contains("2 runs agree (1 of them a failure both caught)"),
        "CLAIM-FAILED: a failure CI and vibecheck both caught, in a job with services, was not counted:\n{text}"
    );
}

/// A real executable (a script would show as its shell) that prints `says`
/// when asked its version and otherwise runs for a second, so a check that
/// runs it is seen running it.
fn fake_toolchain(at: &Path, says: &str) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    let src = at.with_extension("rs");
    std::fs::write(
        &src,
        format!(
            "fn main() {{ if std::env::args().any(|a| a == \"--version\" || a == \"version\") {{ println!({says:?}); }} else {{ std::thread::sleep(std::time::Duration::from_secs(1)); }} }}\n"
        ),
    )
    .unwrap();
    let ok = Command::new("rustc")
        .args(["-o", at.to_str().unwrap(), src.to_str().unwrap()])
        .status()
        .unwrap()
        .success();
    assert!(
        ok,
        "rustc could not build the fake toolchain {}",
        at.display()
    );
}

/// CI pins a toolchain with `setup` and failed once; this repo's own
/// vibecheck.toml checks no version. vibecheck's own PATH has a `tool` that
/// says `outer` and that no check runs; the check runs its own copy, `ran`,
/// from a directory of its own. For `elixir`, `ran` is the version a fake
/// BEAM's install files give. `files` are added to the repo.
fn replays_with_recorded(
    name: &str,
    setup: &str,
    tool: &str,
    outer: &str,
    ran: &str,
    files: &[(&str, &str)],
) -> String {
    let r = Repo::new(name);
    let pinned = WORKFLOW.replace(
        "actions/cache@v4\n        with:\n          path: deps",
        setup,
    );
    r.write(".github/workflows/ci.yml", &pinned);
    for (f, text) in files {
        r.write(f, text);
    }
    let fake = r.root.join("bin").join(tool);
    std::fs::write(&fake, format!("#!/bin/sh\necho '{outer}'\n")).unwrap();
    std::fs::set_permissions(&fake, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let own = r.root.join("own");
    let invoke = if tool == "elixir" {
        let erl = own.join("erl");
        let lib = own.join("elixir/lib");
        std::fs::create_dir_all(erl.join("releases/29")).unwrap();
        std::fs::create_dir_all(lib.join("elixir/ebin")).unwrap();
        std::fs::write(erl.join("releases/start_erl.data"), "15.0 29\n").unwrap();
        std::fs::write(erl.join("releases/29/OTP_VERSION"), "29.1.2\n").unwrap();
        std::fs::write(
            lib.join("elixir/ebin/elixir.app"),
            format!("{{application,elixir,[{{vsn,\"{ran}\"}}]}}.\n"),
        )
        .unwrap();
        fake_toolchain(&own.join("beam.smp"), "unused");
        format!(
            "{} -root {} -elixir_root {}",
            own.join("beam.smp").display(),
            erl.display(),
            lib.display()
        )
    } else {
        fake_toolchain(&own.join(tool), ran);
        format!("PATH={}:$PATH {tool}", own.display())
    };
    r.write(
        "vibecheck.toml",
        &format!(
            "version = 0\n\n[env]\npass = [\"PATH\", \"HOME\"]\n\n[[check]]\nid = \"tests\"\nkind = \"test\"\nrun = {:?}\nrequired = true\n",
            format!("{invoke} && MODE=strict ./check.sh")
        ),
    );
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    r.ci_said(&[(&bad, "failure"), (&good, "success")]);
    r.vc(&["adopt", "--replay", "5", "--need", "2"]).1
}

fn replays_with_recorded_node(name: &str, outer: &str, ran: &str) -> String {
    replays_with_recorded(
        name,
        "actions/setup-node@v4\n        with:\n          node-version: 22",
        "node",
        outer,
        ran,
        &[],
    )
}

#[test]
fn the_toolchain_version_a_run_ran_decides_whether_a_failure_counts() {
    // Each time vibecheck's own PATH offers the other version, which no check runs.
    let same = replays_with_recorded_node("node-same", "v20.1.0", "v22.4.0");
    let other = replays_with_recorded_node("node-other", "v22.4.0", "v20.1.0");
    assert!(
        line_for(&same, "Unit tests").contains("[+] SAFE TO SWITCH OFF")
            && same.contains("2 runs agree (1 of them a failure both caught)")
            && line_for(&other, "Unit tests").contains("[~] NOT YET")
            && other.contains("vibecheck's run there used node 20.1.0, and this job uses node 22")
            && other.contains("(none of them a failure both caught)"),
        "CLAIM-FAILED: the toolchain version a run's checks ran did not decide whether its failure counts:\n\
         --- node 22 ---\n{same}\n--- node 20 ---\n{other}"
    );
}

#[test]
fn a_version_file_setup_names_the_toolchain_a_run_must_have_ran() {
    // As links does: setup-beam reads the version from .tool-versions.
    let run = |name: &str, outer: &str, ran: &str| {
        replays_with_recorded(
            name,
            "erlef/setup-beam@v1\n        with:\n          version-file: .tool-versions\n          version-type: strict",
            "elixir",
            outer,
            ran,
            &[(".tool-versions", "erlang 29.1.2\nelixir 1.20.5-otp-29\n")],
        )
    };
    let same = run(
        "beam-same",
        "Elixir 1.18.3 (compiled with Erlang/OTP 27)",
        "1.20.5",
    );
    let other = run(
        "beam-other",
        "Elixir 1.20.5 (compiled with Erlang/OTP 29)",
        "1.18.3",
    );
    assert!(
        line_for(&same, "Unit tests").contains("[+] SAFE TO SWITCH OFF")
            && line_for(&other, "Unit tests").contains("[~] NOT YET")
            && other.contains("vibecheck's run there used elixir 1.18.3, and this job uses elixir 1.20.5"),
        "CLAIM-FAILED: the Elixir version CI read from .tool-versions did not decide by what the run's checks ran:\n\
         --- elixir 1.20 ---\n{same}\n--- elixir 1.18 ---\n{other}"
    );
}

/// Like links: CI failed at the test step on an old commit and passed on
/// another, and both are replayed with today's vibecheck.toml, whose setup
/// (or check) needs a tool those old commits don't have.
fn replays_with_a_missing_tool(name: &str, setup: &str, check: &str) -> String {
    let r = Repo::new(name);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    r.commit("ok\n");
    r.write("pin.sh", "#!/bin/sh\nexit 0\n");
    std::fs::set_permissions(
        r.repo().join("pin.sh"),
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    r.write(
        "vibecheck.toml",
        &format!(
            "version = 0\n{setup}\n[[check]]\nid = \"tests\"\nkind = \"test\"\nrun = \"{check}\"\nrequired = true\n"
        ),
    );
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "pin the toolchain"]);
    r.ci_said(&[(&bad, "failure"), (&good, "success")]);
    let (_, text) = r.vc(&["adopt", "--replay", "5", "--need", "2"]);
    let replays = r.git(&["ls-tree", "-r", "--name-only", "HEAD", ".vibecheck/adopt"]);
    format!("{text}\n--- replays ---\n{replays}")
}

#[test]
fn a_replay_that_could_not_set_up_is_not_compared() {
    let crashed = replays_with_a_missing_tool(
        "setupcrash",
        "\n[[setup]]\nrun = \"./pin.sh\"\n",
        "MODE=strict ./check.sh",
    );
    let missing = replays_with_a_missing_tool("notool", "", "./pin.sh && MODE=strict ./check.sh");
    let replayed = |t: &str| t.matches("attestation.json").count() == 2;
    assert!(
        replayed(&crashed)
            && line_for(&crashed, "Unit tests").contains("[~] NOT YET")
            && crashed.contains("not compared: vibecheck's setup failed there (`./pin.sh`)")
            && crashed.contains("0 runs agree")
            && replayed(&missing)
            && line_for(&missing, "Unit tests").contains("[~] NOT YET")
            && missing.contains("not compared: vibecheck's `./pin.sh && MODE=strict ./check.sh` could not start a command there (exit 127")
            && missing.contains("0 runs agree"),
        "CLAIM-FAILED: a replay whose setup crashed or whose tool was missing counted as evidence:\n\
         --- setup crashed ---\n{crashed}\n--- tool missing ---\n{missing}"
    );
}

#[test]
fn the_elixir_example_claim_names_a_marker_every_failure_prints() {
    let r = only_ci(
        "exunit",
        ".github/workflows/ci.yml",
        "on: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: mix test\n",
    );
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let agents = std::fs::read_to_string(r.repo().join("AGENTS.md")).unwrap_or_default();
    let claims = std::fs::read_to_string(r.repo().join("claims.toml")).unwrap_or_default();
    let shows = |t: &str| {
        t.contains("fails_with = \"CLAIM-FAILED\"")
            && t.contains("start the test's assert message with CLAIM-FAILED")
            && !t.contains("Assertion with")
    };
    assert!(
        shows(&agents) && shows(&claims),
        "CLAIM-FAILED: the Elixir example claim expects text an ExUnit assert with its own message never prints:\n{agents}\n{claims}\n{text}"
    );
}

#[test]
fn agents_learn_how_this_repo_runs_its_tests() {
    let r = only_ci(
        "agents",
        ".github/workflows/ci.yml",
        "on: [push]\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: mix test --cover\n",
    );
    hand_written(&r, "MIX_ENV=test mise exec -- mix test --cover");
    let (_, text) = r.vc(&["adopt", "--no-github"]);
    let agents = std::fs::read_to_string(r.repo().join("AGENTS.md")).unwrap_or_default();
    assert!(
        agents.contains("runs its tests as `MIX_ENV=test mise exec -- mix test --cover`"),
        "CLAIM-FAILED: AGENTS.md does not tell agents how this repo runs its tests:\n{agents}\n{text}"
    );
}

#[test]
fn a_ci_breakdown_counts_neither_way() {
    let r = Repo::new("breakdown");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let machine = r.commit("ok\nagain\n");
    // CI's own machine broke (its cache step failed) on code whose tests
    // pass; vibecheck passes them.
    r.ci_said(&[(&machine, "failure@cache"), (&good, "success")]);
    let (_, text) = r.vc(&["adopt", "--replay-commit", &machine, "--need", "1"]);
    assert!(
        !text.contains("DISAGREES")
            && line_for(&text, "Unit tests").contains("[~] NOT YET")
            && text.contains("counts neither way"),
        "CLAIM-FAILED: CI breaking on its own machine counted against vibecheck:\n{text}"
    );
}

#[test]
fn every_run_is_listed_with_its_result_and_why() {
    let r = Repo::new("byrun");
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    let machine = r.commit("ok\nagain\n");
    r.ci_said(&[
        (&machine, "failure@cache"),
        (&bad, "failure"),
        (&good, "success"),
    ]);
    let (_, text) = r.vc(&[
        "adopt",
        "--replay-commit",
        &machine,
        "--replay-commit",
        &bad,
        "--replay-commit",
        &good,
        "--need",
        "1",
    ]);
    let (_, json) = r.vc(&["adopt", "--json", "--need", "1"]);
    let run = |c: &str| {
        text.lines()
            .find(|l| l.trim_start().starts_with(&c[..7]))
            .unwrap_or("(no line)")
            .to_string()
    };
    assert!(
        text.contains("run by run:")
            && run(&good).contains("CI passed, vibecheck passed: agrees")
            && run(&bad).contains("CI failed, vibecheck failed: agrees")
            && run(&machine).contains("not compared, CI failed at \"Run actions/cache@v4\"")
            && json.contains("\"runs\":"),
        "CLAIM-FAILED: the report does not say, run by run, what each side did and why:\n{text}\n--- json ---\n{json}"
    );
}

#[test]
fn replay_again_redoes_a_kept_replay() {
    let r = Repo::new("redo");
    // A setup step reading state outside the repo, as a test database is:
    // dirty, it fails.
    let dirty = r.root.join("dirty-db");
    std::fs::write(&dirty, "left over\n").unwrap();
    let _ = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap();
    r.write(
        "vibecheck.toml",
        &format!(
            "{config}\n[[setup]]\nrun = \"test ! -e {}\"\n",
            dirty.display()
        ),
    );
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    r.ci_said(&[(&bad, "failure"), (&good, "success")]);
    let (_, first) = r.vc(&["adopt", "--replay-commit", &bad, "--need", "1"]);
    // The database reset: without --replay-again the kept replay stands.
    std::fs::remove_file(&dirty).unwrap();
    let (_, kept) = r.vc(&["adopt", "--replay-commit", &bad, "--need", "1"]);
    let (_, again) = r.vc(&[
        "adopt",
        "--replay-commit",
        &bad,
        "--replay-again",
        "--need",
        "1",
    ]);
    assert!(
        first.contains("setup failed")
            && kept.contains("setup failed")
            && again.contains("again with this vibecheck.toml")
            && again.contains("runs agree (1 of them a failure both caught)"),
        "CLAIM-FAILED: a kept replay could not be redone:\n--- first ---\n{first}\n--- kept ---\n{kept}\n--- again ---\n{again}"
    );
}

#[test]
fn each_replay_gets_a_clean_database_of_its_own() {
    let r = Repo::new("ownsdb");
    // Stand-ins for PostgreSQL's programs: adopt starts a server with them.
    // A "database" is a file per port; a replay finding one already used
    // fails setup, as old code meeting tables newer code made does.
    for p in ["initdb", "pg_ctl", "createuser"] {
        let path = r.root.join("bin").join(p);
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let _ = r.vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap();
    let db = r.root.join("db");
    r.write(
        "vibecheck.toml",
        &format!(
            "{}\n[[setup]]\nrun = \"f={}-${{PGPORT:-5432}}; test ! -e $f && touch $f\"\n",
            config.replacen("pass = [", "pass = [\"PGPORT\", ", 1),
            db.display()
        ),
    );
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    r.ci_said(&[(&bad, "failure"), (&good, "success")]);
    let (_, text) = r.vc(&[
        "adopt",
        "--replay-commit",
        &bad,
        "--replay-commit",
        &good,
        "--need",
        "2",
    ]);
    assert!(
        !text.contains("setup failed")
            && text.contains("2 runs agree (1 of them a failure both caught)"),
        "CLAIM-FAILED: replays shared one database, so the second met the first's:\n{text}"
    );
}

const PARALLEL_WORKFLOW: &str = "name: CI\non: [push]\njobs:\n  checks:\n    name: Checks\n    runs-on: ubuntu-latest\n    steps:\n\
\x20     - uses: actions/checkout@v4\n      - name: Run checks in parallel\n        env:\n          MODE: strict\n        run: |\n\
\x20         exec ./scripts/ci/run-all.sh 2 <<'CHECKS'\n          Unit: ./check.sh\n          Lint: ./lint.sh\n\
\x20         CHECKS\n";

/// A `gh` that also answers a job's log, from `gh/log-<job>.txt`.
const GH_WITH_LOGS: &str = "#!/bin/sh\nfor a; do path=$a; done\ndir=\"$(dirname \"$0\")/../gh\"\n\
case \"$path\" in\n  */logs) id=${path#*jobs/}; id=${id%%/*}; cat \"$dir/log-$id.txt\" ;;\n\
\x20 *\"/jobs\"*) id=${path#*runs/}; id=${id%%/*}; cat \"$dir/jobs-$id.json\" ;;\n\
\x20 *\"event=push\"*\"page=1\"*) cat \"$dir/runs.json\" ;;\n  *) echo '{\"workflow_runs\":[]}' ;;\nesac\n";

/// GitHub says CI's one-step parallel job ran on each commit with this
/// result, and its log says this.
fn parallel_ci_said(r: &Repo, runs_said: &[(u32, &String, &str, &str)]) {
    let gh = r.root.join("gh");
    let mut runs = Vec::new();
    for &(id, sha, said, log) in runs_said {
        runs.push(format!(
            "{{\"id\":{id},\"path\":\".github/workflows/ci.yml\",\"event\":\"push\",\"head_sha\":\"{sha}\",\
             \"conclusion\":\"{said}\",\"run_attempt\":1,\"html_url\":\"https://github.com/example/app/actions/runs/{id}\"}}"
        ));
        let step = if said == "success" {
            "success"
        } else {
            "failure"
        };
        std::fs::write(
            gh.join(format!("jobs-{id}.json")),
            format!(
                "{{\"jobs\":[{{\"name\":\"Checks\",\"conclusion\":\"{said}\",\
                 \"html_url\":\"https://github.com/example/app/actions/runs/{id}/job/{id}\",\"steps\":[\
                 {{\"number\":1,\"name\":\"Set up job\",\"conclusion\":\"success\"}},\
                 {{\"number\":2,\"name\":\"Run actions/checkout@v4\",\"conclusion\":\"success\"}},\
                 {{\"number\":3,\"name\":\"Run checks in parallel\",\"conclusion\":\"{step}\"}}]}}]}}"
            ),
        )
        .unwrap();
        std::fs::write(gh.join(format!("log-{id}.txt")), log).unwrap();
    }
    std::fs::write(
        gh.join("runs.json"),
        format!("{{\"workflow_runs\":[{}]}}", runs.join(",")),
    )
    .unwrap();
}

#[test]
fn each_command_of_a_parallel_step_counts_on_its_own() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new("parallel");
    let exec =
        |p: &Path| std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    r.write(".github/workflows/ci.yml", PARALLEL_WORKFLOW);
    r.write("scripts/ci/run-all.sh", RUN_ALL);
    r.write("lint.sh", "#!/bin/sh\ngrep -qx clean lint.txt\n");
    r.write("lint.txt", "clean\n");
    exec(&r.repo().join("scripts/ci/run-all.sh"));
    exec(&r.repo().join("lint.sh"));
    std::fs::write(r.root.join("bin/gh"), GH_WITH_LOGS).unwrap();
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "parallel checks"]);
    let _ = r.vc(&["adopt", "--no-github"]);
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    r.write("lint.txt", "dirty\n");
    r.git(&["commit", "-qam", "lint broken"]);
    let lint = r.git(&["rev-parse", "HEAD"]);
    r.write("note.txt", "more\n");
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "note"]);
    let other = r.git(&["rev-parse", "HEAD"]);
    // CI's log names which command failed: Lint where lint broke, and
    // Unit, by chance, at `other`, where vibecheck fails only Lint.
    parallel_ci_said(
        &r,
        &[
            (
                1002,
                &other,
                "failure",
                "FAILED Unit (exit 1, 3s)\npassed Lint (exit 0, 1s)\n",
            ),
            (
                1001,
                &lint,
                "failure",
                "passed Unit (exit 0, 3s)\nFAILED Lint (exit 1, 1s)\n",
            ),
            (1000, &good, "success", "passed Unit\npassed Lint\n"),
        ],
    );
    let (_, text) = r.vc(&[
        "adopt",
        "--replay-commit",
        &other,
        "--replay-commit",
        &lint,
        "--replay-commit",
        &good,
        "--need",
        "1",
    ]);
    let run = |c: &str| {
        text.lines()
            .find(|l| l.trim_start().starts_with(&c[..7]))
            .unwrap_or("(no line)")
            .to_string()
    };
    assert!(
        run(&lint).contains("CI failed, vibecheck failed: agrees")
            && run(&other).contains("DISAGREES")
            && text.contains("\"Run checks in parallel / Unit\""),
        "CLAIM-FAILED: a parallel step's commands were judged as one, so failures at different commands agreed:\n{text}"
    );
}

#[test]
fn a_replays_database_is_found_through_pg_config() {
    use std::os::unix::fs::PermissionsExt;
    let r = Repo::new("pgconfig");
    // PostgreSQL's server programs only where pg_config says, as on Debian.
    let pgbin = r.root.join("pgbin");
    std::fs::create_dir_all(&pgbin).unwrap();
    let started = r.root.join("started");
    for p in ["initdb", "pg_ctl", "createuser"] {
        let path = pgbin.join(p);
        std::fs::write(&path, format!("#!/bin/sh\ntouch {}\n", started.display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let cfg = r.root.join("bin/pg_config");
    std::fs::write(&cfg, format!("#!/bin/sh\necho {}\n", pgbin.display())).unwrap();
    std::fs::set_permissions(&cfg, std::fs::Permissions::from_mode(0o755)).unwrap();
    // No other PostgreSQL on PATH.
    let path = std::env::join_paths(
        std::iter::once(r.root.join("bin")).chain(
            std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .filter(|d| !d.join("initdb").exists()),
        ),
    )
    .unwrap();
    let vc = |args: &[&str]| {
        let out = r.command(BIN, args).env("PATH", &path).output().unwrap();
        format!(
            "{}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    };
    let _ = vc(&["adopt", "--no-github"]);
    let config = std::fs::read_to_string(r.repo().join("vibecheck.toml")).unwrap();
    r.write(
        "vibecheck.toml",
        &config.replacen("pass = [", "pass = [\"PGPORT\", ", 1),
    );
    r.git(&["add", "-A"]);
    r.git(&["commit", "-qm", "adopt"]);
    let good = r.git(&["rev-parse", "HEAD"]);
    let bad = r.commit("broken\n");
    r.ci_said(&[(&bad, "failure"), (&good, "success")]);
    let text = vc(&["adopt", "--replay-commit", &bad, "--need", "1"]);
    assert!(
        started.exists() && !text.contains("shared this machine's database"),
        "CLAIM-FAILED: the PostgreSQL pg_config names was not used for a replay's own database:\n{text}"
    );
}
