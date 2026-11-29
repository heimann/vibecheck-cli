//! End to end through the real binary: verify a scratch repo, validate the
//! bundle from a second clone, and reject the ways a false pass could sneak in.

// Tests may unwrap: a panic is the failure report (TigerStyle rule applies outside tests).
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

struct Scratch {
    root: PathBuf,
}

impl Scratch {
    fn new(name: &str) -> Scratch {
        let root =
            std::env::temp_dir().join(format!("vibecheck-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("repo")).unwrap();
        Scratch { root }
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn run(&self, cwd: &Path, home: &str, program: &str, args: &[&str]) -> Output {
        Command::new(program)
            .args(args)
            .current_dir(cwd)
            .env("HOME", self.root.join(home))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap()
    }

    fn git(&self, args: &[&str]) {
        let out = self.run(&self.repo(), "home", "git", args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn vc(&self, cwd: &Path, home: &str, args: &[&str]) -> (i32, String) {
        let out = self.run(cwd, home, BIN, args);
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn commit_config(s: &Scratch, checks: &str) {
    let config = format!("version = 0\n[env]\npass = [\"PATH\"]\n{checks}");
    std::fs::write(s.repo().join("vibecheck.toml"), config).unwrap();
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "config"]);
}

const PASSING: &str =
    "[[check]]\nid = \"ok\"\nkind = \"test\"\nrun = \"echo ok\"\nrequired = true\n";

fn setup(name: &str) -> Scratch {
    let s = Scratch::new(name);
    s.git(&["init", "-q", "-b", "main", "."]);
    std::fs::write(s.repo().join("a.txt"), "a\n").unwrap();
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "init"]);
    let (code, _) = s.vc(&s.repo(), "home", &["init"]);
    assert_eq!(code, 0);
    s
}

/// The commit the last verify in `repo` checked: the parent of the proof
/// commit it made, or HEAD when it made none.
fn verified_head(s: &Scratch, repo: &Path) -> String {
    let out = s.run(repo, "home", "git", &["log", "-1", "--format=%s%n%P%n%H"]);
    let text = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    let proof = lines[0].starts_with("vibecheck: ");
    (if proof { lines[1] } else { lines[2] }).to_string()
}

fn bundle_dir(s: &Scratch) -> PathBuf {
    s.repo()
        .join(".vibecheck/out")
        .join(verified_head(s, &s.repo()))
}

/// The value of a string field in canonical bundle JSON.
fn field(json: &str, name: &str) -> String {
    let start = json.find(&format!("\"{name}\":\"")).unwrap() + name.len() + 4;
    json[start..].split('"').next().unwrap().to_string()
}

/// A bundle verified on machine `home`, and a clone of the repo on machine
/// `other` that has never run `vibecheck init` and has verified it too.
fn two_machines(name: &str) -> (Scratch, PathBuf, PathBuf) {
    let s = setup(name);
    commit_config(&s, PASSING);
    assert_eq!(s.vc(&s.repo(), "home", &["verify"]).0, 0);
    let dir = bundle_dir(&s);
    let clone = s.root.join("clone");
    let out = s.run(
        &s.root,
        "other",
        "git",
        &[
            "clone",
            "-q",
            s.repo().to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    assert!(out.status.success());
    // verify on a fresh machine (no init) makes its own key.
    let (code, text) = s.vc(&clone, "other", &["verify"]);
    assert_eq!(code, 0, "{text}");
    (s, clone, dir)
}

#[test]
fn bundles_validate_anywhere_without_key_setup_and_strict_mode_pins_signers() {
    let (s, clone, dir) = two_machines("clone");
    let bundle = dir.to_str().unwrap();
    // A machine with no vibecheck setup at all accepts it, and says the
    // signer is not vouched for.
    let (code, text) = s.vc(&clone, "third", &["validate", bundle]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("nobody vouched for"), "{text}");
    assert!(text.ends_with("VALID: pass\n"));
    // The path verify prints, the file itself, works as well as its directory.
    let file = dir.join("attestation.json");
    let (code, text) = s.vc(&clone, "third", &["validate", file.to_str().unwrap()]);
    assert_eq!(code, 0, "{text}");

    let other_key = s.root.join("other/.config/vibecheck/signing_key.pub");
    let home_key = s.root.join("home/.config/vibecheck/signing_key.pub");
    assert_ne!(
        std::fs::read(&other_key).unwrap(),
        std::fs::read(&home_key).unwrap()
    );
    // Strict mode: only listed keys (and the machine's own) are accepted.
    let strict_other = [
        "validate",
        bundle,
        "--trusted-key",
        other_key.to_str().unwrap(),
    ];
    let (code, text) = s.vc(&clone, "third", &strict_other);
    assert_eq!(
        code, 1,
        "a signer missing from --trusted-key must be rejected: {text}"
    );
    assert!(text.contains("not in your trusted keys"), "{text}");
    let strict_home = [
        "validate",
        bundle,
        "--trusted-key",
        home_key.to_str().unwrap(),
    ];
    let (code, text) = s.vc(&clone, "third", &strict_home);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("a key in your trusted keys"), "{text}");
    let trusted_keys = s.root.join("third/.config/vibecheck/trusted_keys");
    std::fs::create_dir_all(trusted_keys.parent().unwrap()).unwrap();
    std::fs::write(&trusted_keys, std::fs::read(&other_key).unwrap()).unwrap();
    assert_eq!(
        s.vc(&clone, "third", &["validate", bundle]).0,
        1,
        "a trusted_keys file turns on strict mode"
    );
}

#[test]
fn validate_checks_the_bundle_against_the_key_it_carries() {
    let (s, clone, dir) = two_machines("swap");
    let bundle = dir.to_str().unwrap();
    let file = dir.join("attestation.json");
    let original = std::fs::read_to_string(&file).unwrap();
    let other_bundle = std::fs::read_to_string(
        clone
            .join(".vibecheck/out")
            .join(verified_head(&s, &clone))
            .join("attestation.json"),
    )
    .unwrap();
    // Swapping in another real key, with a matching key id, breaks the
    // signature.
    let swapped = original
        .replace(
            &field(&original, "public_key"),
            &field(&other_bundle, "public_key"),
        )
        .replace(&field(&original, "key_id"), &field(&other_bundle, "key_id"));
    assert_ne!(swapped, original);
    std::fs::write(&file, &swapped).unwrap();
    let (code, text) = s.vc(&clone, "third", &["validate", bundle]);
    assert_eq!(code, 1, "swapped key: {text}");
    assert!(text.contains("signature does not match"), "{text}");

    // An older bundle with no public key is rejected plainly.
    let old = original.replace(
        &format!(",\"public_key\":\"{}\"", field(&original, "public_key")),
        "",
    );
    std::fs::write(&file, &old).unwrap();
    let (code, text) = s.vc(&clone, "third", &["validate", bundle]);
    assert_eq!(code, 1);
    assert!(text.contains("older vibecheck"), "{text}");
    std::fs::write(&file, &original).unwrap();
    assert_eq!(s.vc(&clone, "third", &["validate", bundle]).0, 0);
}

#[test]
fn validate_rejects_edited_logs_results_and_other_trees() {
    let s = setup("tamper");
    commit_config(&s, &format!("{PASSING}[[check]]\nid = \"opt\"\nkind = \"lint\"\nrun = \"exit 3\"\nrequired = false\n"));
    assert_eq!(s.vc(&s.repo(), "home", &["verify"]).0, 0);
    let dir = bundle_dir(&s);
    let bundle = dir.to_str().unwrap();
    let log = dir.join("logs/ok.log");
    let original_log = std::fs::read(&log).unwrap();
    std::fs::write(&log, b"forged\n").unwrap();
    assert_eq!(
        s.vc(&s.repo(), "home", &["validate", bundle]).0,
        1,
        "edited log"
    );
    std::fs::write(&log, &original_log).unwrap();
    let file = dir.join("attestation.json");
    let original = std::fs::read_to_string(&file).unwrap();
    std::fs::write(
        &file,
        original.replace("\"exit_code\":3", "\"exit_code\":0"),
    )
    .unwrap();
    assert_eq!(
        s.vc(&s.repo(), "home", &["validate", bundle]).0,
        1,
        "edited exit code"
    );
    std::fs::write(&file, &original).unwrap();
    assert_eq!(
        s.vc(
            &s.repo(),
            "home",
            &["validate", bundle, "--commit", "HEAD~2"]
        )
        .0,
        1,
        "other tree"
    );
    assert_eq!(
        s.vc(&s.repo(), "home", &["validate", bundle]).0,
        0,
        "restored bundle"
    );
}

#[test]
fn failing_hanging_or_tree_editing_checks_never_pass() {
    let s = setup("fail");
    let checks = "[[check]]\nid = \"hang\"\nkind = \"test\"\nrun = \"sleep 30\"\nrequired = true\ntimeout_secs = 1\n";
    commit_config(&s, checks);
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("timed out"));
    let bundle = bundle_dir(&s);
    assert_eq!(
        s.vc(&s.repo(), "home", &["validate", bundle.to_str().unwrap()])
            .0,
        1
    );
    commit_config(&s, &format!("{PASSING}[[check]]\nid = \"edit\"\nkind = \"test\"\nrun = \"echo x >> a.txt\"\nrequired = false\n"));
    assert_eq!(
        s.vc(&s.repo(), "home", &["verify"]).0,
        1,
        "a check that edits tracked files fails the run"
    );
}

#[test]
fn dirty_checkout_is_refused_and_user_checkout_untouched() {
    let s = setup("dirty");
    commit_config(&s, PASSING);
    std::fs::write(s.repo().join("new.txt"), "x").unwrap();
    assert_eq!(s.vc(&s.repo(), "home", &["verify"]).0, 3);
    std::fs::remove_file(s.repo().join("new.txt")).unwrap();
    assert_eq!(s.vc(&s.repo(), "home", &["verify"]).0, 0);
    let status = s.run(&s.repo(), "home", "git", &["status", "--porcelain"]);
    assert!(
        status.stdout.is_empty(),
        "verify must not modify the checkout"
    );
    let list = s.run(
        &s.repo(),
        "home",
        "git",
        &["worktree", "list", "--porcelain"],
    );
    assert_eq!(
        String::from_utf8_lossy(&list.stdout)
            .matches("worktree ")
            .count(),
        1,
        "worktree removed"
    );
}

/// Ctrl-C mid-check: the check's process group dies, the worktree is removed
/// (invariant 5), no bundle appears, and verify exits 130.
#[test]
fn interrupt_kills_the_check_and_removes_the_worktree() {
    let s = setup("interrupt");
    let pid_file = s.root.join("check.pid");
    let checks = format!(
        "[[check]]\nid = \"slow\"\nkind = \"test\"\nrun = \"echo $$ > {}; sleep 30\"\nrequired = true\n",
        pid_file.display()
    );
    commit_config(&s, &checks);
    let mut child = Command::new(BIN)
        .arg("verify")
        .current_dir(s.repo())
        .env("HOME", s.root.join("home"))
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let started = (0..500).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::read_to_string(&pid_file).is_ok_and(|p| p.ends_with('\n'))
    });
    assert!(started, "the check never started");
    let kill = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(kill.success());
    let status = child.wait().unwrap();
    assert_eq!(status.code(), Some(130));
    let check_pid = std::fs::read_to_string(&pid_file).unwrap();
    let alive = Command::new("kill")
        .args(["-0", check_pid.trim()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap();
    assert!(!alive.success(), "the check outlived the interrupt");
    let list = s.run(
        &s.repo(),
        "home",
        "git",
        &["worktree", "list", "--porcelain"],
    );
    assert_eq!(
        String::from_utf8_lossy(&list.stdout)
            .matches("worktree ")
            .count(),
        1,
        "worktree removed"
    );
    assert!(!bundle_dir(&s).exists(), "no bundle after an interrupt");
}

#[test]
fn caches_keep_relative_links_and_survive_between_runs() {
    let s = setup("cache");
    // Like Mix's _build: a relative link inside the cache that points back into
    // the worktree, which only resolves if the cache sits in the worktree itself.
    let checks = "cache_dirs = [\"build/out\"]\n[[check]]\nid = \"build\"\nkind = \"test\"\n\
        run = \"if [ -e build/out/seen ]; then echo warm; else echo cold; touch build/out/seen; fi; \
        ln -sfn ../../a.txt build/out/a && cat build/out/a\"\nrequired = true\n";
    commit_config(&s, checks);
    for expected in ["cold", "warm"] {
        let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
        assert_eq!(code, 0, "{text}");
        let log = std::fs::read_to_string(bundle_dir(&s).join("logs/build.log")).unwrap();
        assert_eq!(log, format!("{expected}\na\n"));
    }
    assert!(
        !s.repo().join("build").exists(),
        "the cache never lands in the checkout"
    );
}

/// Runs git in a bare remote and returns its stdout.
fn in_remote(s: &Scratch, remote: &Path, args: &[&str]) -> String {
    let mut all = vec!["-C", remote.to_str().unwrap()];
    all.extend_from_slice(args);
    String::from_utf8(s.run(&s.root, "home", "git", &all).stdout).unwrap()
}

/// A repo whose config publishes run logs to `origin`, a bare repo beside it.
fn publishing_repo(name: &str) -> (Scratch, PathBuf) {
    let s = setup(name);
    let remote = s.root.join("remote.git");
    let path = remote.to_str().unwrap();
    let ok = s.run(
        &s.root,
        "home",
        "git",
        &["init", "-q", "--bare", "-b", "main", path],
    );
    assert!(ok.status.success());
    s.git(&["remote", "add", "origin", path]);
    let runs = "[runs]\nremote = \"origin\"\nbranch = \"vibecheck-runs\"\nfull_results = true\n";
    commit_config(&s, &format!("{PASSING}{runs}"));
    s.git(&["push", "-q", "origin", "main"]);
    (s, remote)
}

#[test]
fn run_logs_reach_the_remote_branch_without_touching_the_checkout() {
    let (s, remote) = publishing_repo("publish");
    let files = || -> Vec<String> {
        let out = in_remote(
            &s,
            &remote,
            &["ls-tree", "--name-only", "vibecheck-runs", "runs/"],
        );
        out.lines().map(String::from).collect()
    };
    let branch_file =
        |path: &str| in_remote(&s, &remote, &["show", &format!("vibecheck-runs:{path}")]);

    // A remote that cannot be reached leaves the run and its exit code alone,
    // and the next run publishes both lines.
    s.git(&["remote", "set-url", "origin", "/nonexistent/remote.git"]);
    let out = s.run(&s.repo(), "home", BIN, &["verify"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stderr).contains("run log not published"));
    s.git(&["remote", "set-url", "origin", remote.to_str().unwrap()]);
    assert_eq!(s.vc(&s.repo(), "home", &["verify"]).0, 0);
    let mine = files();
    assert_eq!(mine.len(), 1, "{mine:?}");
    let lines = branch_file(&mine[0]);
    assert_eq!(lines.lines().count(), 2);
    assert!(lines.contains("\"result\":\"pass\"") && lines.contains("\"steps\":[{"));

    // The checkout, its index and its branches are as they were.
    let status = s.run(&s.repo(), "home", "git", &["status", "--porcelain"]);
    assert!(status.stdout.is_empty());
    let branches = s.run(
        &s.repo(),
        "home",
        "git",
        &["branch", "--format=%(refname:short)"],
    );
    assert_eq!(String::from_utf8(branches.stdout).unwrap(), "main\n");

    // A second checkout publishes its own file beside the first.
    let clone = s.root.join("clone");
    let args = [
        "clone",
        "-q",
        remote.to_str().unwrap(),
        clone.to_str().unwrap(),
    ];
    assert!(s.run(&s.root, "other", "git", &args).status.success());
    assert_eq!(s.vc(&clone, "other", &["verify"]).0, 0);
    let both = files();
    assert_eq!(both.len(), 2, "{both:?}");
    assert!(both.contains(&mine[0]));
    assert_eq!(
        branch_file(&mine[0]),
        lines,
        "another checkout never rewrites this one's file"
    );
}

#[test]
fn full_results_reach_a_hidden_ref_that_validates_elsewhere() {
    let (s, remote) = publishing_repo("results");
    assert_eq!(s.vc(&s.repo(), "home", &["verify"]).0, 0);
    let head = verified_head(&s, &s.repo());
    let refs = in_remote(
        &s,
        &remote,
        &[
            "for-each-ref",
            "--format=%(refname)",
            "refs/vibecheck/results/",
        ],
    );
    let refs: Vec<&str> = refs.lines().collect();
    assert_eq!(refs.len(), 1, "{refs:?}");
    assert!(refs[0].starts_with(&format!("refs/vibecheck/results/{}/", head.trim())));

    // A normal clone does not download it; fetching it by name does, and the
    // bundle validates there against the commit it attests.
    let clone = s.root.join("clone");
    let args = [
        "clone",
        "-q",
        remote.to_str().unwrap(),
        clone.to_str().unwrap(),
    ];
    assert!(s.run(&s.root, "other", "git", &args).status.success());
    let git = |args: &[&str]| s.run(&clone, "other", "git", args);
    assert!(!git(&["rev-parse", "--verify", "-q", refs[0]])
        .status
        .success());
    assert!(
        git(&["fetch", "-q", "origin", &format!("{}:{}", refs[0], refs[0])])
            .status
            .success()
    );
    let out = s.root.join("fetched");
    let worktree = [
        "worktree",
        "add",
        "-q",
        "--detach",
        out.to_str().unwrap(),
        refs[0],
    ];
    assert!(git(&worktree).status.success());
    let (code, text) = s.vc(
        &clone,
        "third",
        &["validate", out.to_str().unwrap(), "--commit", head.trim()],
    );
    assert_eq!(code, 0, "{text}");
}

#[test]
fn full_results_are_not_pushed_when_a_log_holds_a_scrubbed_value() {
    let (s, remote) = publishing_repo("leak");
    // Like a test that prints a credential it read from a file.
    std::fs::write(s.repo().join("creds.txt"), "tok3n-not-for-logs\n").unwrap();
    let leaky =
        "[[check]]\nid = \"leak\"\nkind = \"test\"\nrun = \"cat creds.txt\"\nrequired = false\n";
    let runs = "[runs]\nremote = \"origin\"\nbranch = \"vibecheck-runs\"\nfull_results = true\n";
    commit_config(&s, &format!("{PASSING}{leaky}{runs}"));
    let out = Command::new(BIN)
        .arg("verify")
        .current_dir(s.repo())
        .env("HOME", s.root.join("home"))
        .env("VIBE_TEST_TOKEN", "tok3n-not-for-logs")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "the bundle and exit code are unchanged"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("value of VIBE_TEST_TOKEN"), "{stderr}");
    assert!(
        !stderr.contains("tok3n-not-for-logs"),
        "the warning names the variable, never its value"
    );
    let refs = in_remote(&s, &remote, &["for-each-ref", "refs/vibecheck/results/"]);
    assert!(refs.is_empty(), "{refs}");
    // Nor is the proof committed, since committed logs leave with every push.
    assert!(stderr.contains("proof not committed"), "{stderr}");
    let subject = s.run(&s.repo(), "home", "git", &["log", "-1", "--format=%s"]);
    assert_eq!(String::from_utf8(subject.stdout).unwrap(), "config\n");
    let status = s.run(&s.repo(), "home", "git", &["status", "--porcelain"]);
    assert!(status.stdout.is_empty(), "nothing left staged");
    assert!(
        !in_remote(&s, &remote, &["ls-tree", "-r", "vibecheck-runs"]).is_empty(),
        "the run record still goes"
    );
}

/// Checks running together, with real processes: two checks that each wait
/// for the other to have started can only pass together; two sharing a lock
/// never overlap; the bundle lists checks in config order whatever order they
/// end in; and an interrupt kills every check still running.
#[test]
fn checks_run_together_but_never_two_sharing_a_lock() {
    let s = setup("parallel");
    let m = s.root.join("marks");
    std::fs::create_dir_all(&m).unwrap();
    let m = m.display();
    // a and b each wait up to 5 s for the other's mark: they pass only if they overlap.
    // x and y share a lock; each marks itself, waits, and fails if the other is marked.
    let config = format!(
        "version = 0\nparallel = 4\n[env]\npass = [\"PATH\"]\n\
         [[check]]\nid = \"a\"\nkind = \"test\"\nrun = \"touch {m}/a; for i in $(seq 50); do [ -e {m}/b ] && exit 0; sleep 0.1; done; exit 1\"\nrequired = true\n\
         [[check]]\nid = \"b\"\nkind = \"test\"\nrun = \"touch {m}/b; for i in $(seq 50); do [ -e {m}/a ] && exit 0; sleep 0.1; done; exit 1\"\nrequired = true\n\
         [[check]]\nid = \"x\"\nkind = \"test\"\nrun = \"touch {m}/in-x; sleep 1; [ ! -e {m}/in-y ]; r=$?; rm {m}/in-x; exit $r\"\nrequired = true\nlocks = [\"db\"]\n\
         [[check]]\nid = \"y\"\nkind = \"test\"\nrun = \"touch {m}/in-y; sleep 1; [ ! -e {m}/in-x ]; r=$?; rm {m}/in-y; exit $r\"\nrequired = true\nlocks = [\"db\"]\n"
    );
    std::fs::write(s.repo().join("vibecheck.toml"), config).unwrap();
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "config"]);
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 0, "{text}");
    let bundle = std::fs::read_to_string(bundle_dir(&s).join("attestation.json")).unwrap();
    let order: Vec<usize> = [
        "\"id\":\"a\"",
        "\"id\":\"b\"",
        "\"id\":\"x\"",
        "\"id\":\"y\"",
    ]
    .iter()
    .map(|id| bundle.find(id).unwrap())
    .collect();
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "checks in config order"
    );
    let bundle_path = bundle_dir(&s);
    assert_eq!(
        s.vc(
            &s.repo(),
            "home",
            &["validate", bundle_path.to_str().unwrap()]
        )
        .0,
        0
    );
}

#[test]
fn interrupt_kills_every_check_running_together() {
    let s = setup("interrupt-together");
    let pids = s.root.join("pids");
    std::fs::create_dir_all(&pids).unwrap();
    let p = pids.display();
    let config = format!(
        "version = 0\nparallel = 2\n[env]\npass = [\"PATH\"]\n\
         [[check]]\nid = \"one\"\nkind = \"test\"\nrun = \"echo $$ > {p}/one; sleep 30\"\nrequired = true\n\
         [[check]]\nid = \"two\"\nkind = \"test\"\nrun = \"echo $$ > {p}/two; sleep 30\"\nrequired = true\n"
    );
    std::fs::write(s.repo().join("vibecheck.toml"), config).unwrap();
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "config"]);
    let mut child = Command::new(BIN)
        .arg("verify")
        .current_dir(s.repo())
        .env("HOME", s.root.join("home"))
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let read = |n: &str| {
        std::fs::read_to_string(pids.join(n))
            .ok()
            .filter(|p| p.ends_with('\n'))
    };
    let started = (0..500).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        read("one").is_some() && read("two").is_some()
    });
    assert!(started, "both checks never started together");
    assert!(Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap()
        .success());
    assert_eq!(child.wait().unwrap().code(), Some(130));
    for n in ["one", "two"] {
        let alive = Command::new("kill")
            .args(["-0", read(n).unwrap().trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!alive.success(), "check {n} outlived the interrupt");
    }
    let list = s.run(
        &s.repo(),
        "home",
        "git",
        &["worktree", "list", "--porcelain"],
    );
    assert_eq!(
        String::from_utf8_lossy(&list.stdout)
            .matches("worktree ")
            .count(),
        1
    );
    assert!(!bundle_dir(&s).exists(), "no bundle after an interrupt");
}

/// The proof is committed on the branch but left out of the tree it attests:
/// nothing in `.vibecheck/` reaches the checks, a later run on the proof
/// commit attests the same tree, a plain clone validates the committed
/// bundle, and any code change after it is rejected.
#[test]
fn proofs_are_committed_and_validate_from_a_plain_clone() {
    let s = setup("commit");
    let own = "[[check]]\nid = \"own\"\nkind = \"test\"\nrun = \"test ! -e .vibecheck\"\nrequired = true\n";
    commit_config(&s, &format!("{PASSING}{own}"));
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 0, "{text}");
    let head = verified_head(&s, &s.repo());
    let rel = format!(".vibecheck/out/{head}");
    let args = ["ls-tree", "-r", "--name-only", "HEAD", "--", &rel];
    let listed = String::from_utf8(s.run(&s.repo(), "home", "git", &args).stdout).unwrap();
    assert!(
        listed.contains("attestation.json") && listed.contains("logs/own.log"),
        "{listed}"
    );
    let status = s.run(&s.repo(), "home", "git", &["status", "--porcelain"]);
    assert!(status.stdout.is_empty(), "the checkout is clean");

    // The proof commit holds the same code; its first proof (inside the worktree's
    // .vibecheck/, removed before the checks) is not counted as a change.
    let (code, text) = s.vc(&s.repo(), "home", &["verify", "--base", "HEAD~1"]);
    assert_eq!(code, 0, "{text}");
    let first = std::fs::read_to_string(s.repo().join(&rel).join("attestation.json")).unwrap();
    let second = std::fs::read_to_string(bundle_dir(&s).join("attestation.json")).unwrap();
    assert_eq!(field(&first, "tree_hash"), field(&second, "tree_hash"));
    assert!(second.contains("\"files_changed\":0"), "{second}");

    let (repo, clone) = (s.repo(), s.root.join("clone"));
    let args = [
        "clone",
        "-q",
        repo.to_str().unwrap(),
        clone.to_str().unwrap(),
    ];
    assert!(s.run(&s.root, "other", "git", &args).status.success());
    let bundle = clone.join(&rel);
    let bundle = bundle.to_str().unwrap();
    let (code, text) = s.vc(&clone, "other", &["validate", bundle]);
    assert_eq!(code, 0, "{text}");
    std::fs::write(clone.join("a.txt"), "changed\n").unwrap();
    let out = s.run(&clone, "other", "git", &["commit", "-qam", "change"]);
    assert!(out.status.success());
    assert_eq!(
        s.vc(&clone, "other", &["validate", bundle]).0,
        1,
        "a code change after the proof"
    );
}

/// A claim's test that checks `row.html` for a link, printing an
/// assertion failure when there is none.
const LINK_TEST: &str =
    "grep -q href row.html || { echo 'AssertionError: no link in row'; exit 1; }\n";

const LINK_CLAIM: &str = "version = 0\n[[claim]]\nid = \"names-link\"\nsays = \"Each collection name links to its collection.\"\n\
[claim.test]\nrun = \"sh tests/link.sh\"\nfiles = [\"tests/link.sh\"]\nfails_with = \"AssertionError\"\n";

/// main has a plain-text row; branch `feature` is checked out, ready for a change.
fn claims_repo(name: &str) -> Scratch {
    let s = setup(name);
    std::fs::write(s.repo().join("row.html"), "<span>Reading</span>\n").unwrap();
    commit_config(&s, PASSING);
    s.git(&["checkout", "-qb", "feature"]);
    s
}

fn commit_all(s: &Scratch, files: &[(&str, &str)]) {
    for (path, text) in files {
        let p = s.repo().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "change"]);
}

const LINKED_ROW: &str = "<a href=\"/collections/1\">Reading</a>\n";

#[test]
fn a_claim_is_shown_only_when_its_test_fails_on_the_old_code() {
    let s = claims_repo("claim-shown");
    commit_all(
        &s,
        &[
            ("row.html", LINKED_ROW),
            ("claims.toml", LINK_CLAIM),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("PASS: change shown, nothing else broke"),
        "{text}"
    );
    assert!(text.contains("AssertionError: no link in row"), "{text}");
    let bundle = bundle_dir(&s);
    let (code, out) = s.vc(&s.repo(), "home", &["validate", bundle.to_str().unwrap()]);
    assert_eq!(code, 0, "{out}");
}

#[test]
fn a_crash_or_a_pass_on_the_old_code_is_not_shown_and_fails() {
    // The test crashes on the old code: it exits 1 without the failure text.
    let s = claims_repo("claim-crash");
    let crash = "test -f helper.sh || exit 2\ngrep -q href row.html\n";
    commit_all(
        &s,
        &[
            ("row.html", LINKED_ROW),
            ("helper.sh", "true\n"),
            ("claims.toml", LINK_CLAIM),
            ("tests/link.sh", crash),
        ],
    );
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("crashed rather than failed a check"),
        "{text}"
    );

    // The test passes on the old code: it doesn't test the change.
    let s = claims_repo("claim-old-pass");
    commit_all(
        &s,
        &[
            ("row.html", LINKED_ROW),
            ("claims.toml", LINK_CLAIM),
            (
                "tests/link.sh",
                "grep -q Reading row.html || { echo AssertionError; exit 1; }\n",
            ),
        ],
    );
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("PASSED, so the test doesn't test the change"),
        "{text}"
    );
}

#[test]
fn no_new_claim_fails_unless_a_reason_is_given_and_kept_claims_are_rechecked() {
    let s = claims_repo("claim-reason");
    commit_all(
        &s,
        &[
            ("row.html", LINKED_ROW),
            ("claims.toml", LINK_CLAIM),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    s.git(&["checkout", "-q", "main"]);
    s.git(&["merge", "-q", "--ff-only", "feature"]);
    s.git(&["checkout", "-qb", "refactor"]);
    commit_all(&s, &[("notes.md", "refactor\n")]);
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 1, "silence fails: {text}");
    assert!(text.contains("no new claim and no reason"), "{text}");
    let (code, text) = s.vc(
        &s.repo(),
        "home",
        &["verify", "--nothing-to-show", "docs only"],
    );
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("change not shown"), "{text}");
    // The claim depends on the whole tree, so a change anywhere is code its
    // test may not cover.
    assert!(
        text.contains("[o] HOLDS FOR OLD CASES ONLY  CHECKED / SELF-SIGNED claim names-link"),
        "{text}"
    );
    assert!(
        text.contains("touched code it depends on: notes.md"),
        "{text}"
    );

    // Breaking a kept claim fails the run and names it.
    commit_all(&s, &[("row.html", "<span>Reading</span>\n")]);
    let (code, text) = s.vc(&s.repo(), "home", &["verify", "--nothing-to-show", "x"]);
    assert_eq!(code, 1, "{text}");
    assert!(
        text.contains("[X] BROKEN (test fails now)      claim names-link"),
        "{text}"
    );

    // Removing a claim is flagged, not blocked.
    commit_all(
        &s,
        &[("row.html", LINKED_ROW), ("claims.toml", "version = 0\n")],
    );
    let (code, text) = s.vc(&s.repo(), "home", &["verify", "--nothing-to-show", "x"]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("[!] FLAG: claim names-link was removed"),
        "{text}"
    );
}

#[test]
fn a_repo_without_claims_passes_as_not_set_up() {
    let s = claims_repo("claim-none");
    commit_all(&s, &[("row.html", LINKED_ROW)]);
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("no claims.toml"), "{text}");
}

/// `vibecheck <name>` and plain `vibecheck`: the state follows the evidence a
/// second machine can re-check, never a record, and only proven exits 0.
#[test]
fn lookups_say_proven_only_for_evidence_that_checks_out() {
    let s = setup("lookup");
    commit_config(&s, PASSING);
    let head = verified_head(&s, &s.repo());
    let (code, text) = s.vc(&s.repo(), "home", &["HEAD"]);
    assert_eq!(code, 5, "{text}");
    assert!(text.contains("NOT RUN"), "{text}");

    // Plain `vibecheck` runs it; the second time it is already proven. On
    // main with no remote, main is the change itself, so the base is given.
    assert_eq!(s.vc(&s.repo(), "home", &["--base", "HEAD~1"]).0, 0);
    let (code, text) = s.vc(&s.repo(), "home", &[]);
    assert_eq!(code, 0, "{text}");
    assert!(
        text.contains("PROVEN HERE") && text.contains("already proven"),
        "{text}"
    );

    // Another machine finds the committed proof, under the commit it proves
    // and under the proof commit on top of it, and says nobody vouched for the key.
    let clone = s.root.join("clone");
    let repo = s.repo();
    let args = [
        "clone",
        "-q",
        repo.to_str().unwrap(),
        clone.to_str().unwrap(),
    ];
    assert!(s.run(&s.root, "other", "git", &args).status.success());
    for name in [head.as_str(), "HEAD"] {
        let (code, text) = s.vc(&clone, "other", &[name, "--json"]);
        assert_eq!(code, 0, "{text}");
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["state"], "proven_here");
        assert_eq!(v["latest"]["signer"]["trust"], "unvouched");
        assert_eq!(v["latest"]["session"]["self_reported"], true);
    }

    // An edited log, in any copy, makes it CAN'T TELL, never proven.
    let log = clone.join(".vibecheck/out").join(&head).join("logs/ok.log");
    std::fs::write(&log, "ok, honestly\n").unwrap();
    let (code, text) = s.vc(&clone, "other", &[&head]);
    assert_eq!(code, 7, "{text}");
    assert!(
        text.contains("CAN'T TELL") && text.contains("does not match its hash"),
        "{text}"
    );

    // With the full results gone, a line in runs.jsonl is only a record.
    std::fs::remove_dir_all(s.repo().join(".vibecheck/out")).unwrap();
    s.git(&["reset", "-q", "--hard", &head]);
    let (code, text) = s.vc(&s.repo(), "home", &[&head]);
    assert_eq!(code, 6, "{text}");
    assert!(text.contains("RECORDED, NOT CHECKED"), "{text}");
}

#[test]
fn explain_and_logs_show_why_a_change_failed() {
    let s = setup("explain");
    let failing = "[[check]]\nid = \"tests\"\nkind = \"test\"\nrun = \"echo expected 3 got 4; exit 1\"\nrequired = true\n";
    commit_config(&s, failing);
    assert_eq!(s.vc(&s.repo(), "home", &["--base", "HEAD~1"]).0, 1);
    let (code, text) = s.vc(&s.repo(), "home", &["explain", "HEAD", "--json"]);
    assert_eq!(code, 1, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["schema"], "vibecheck/explain/v1");
    assert_eq!(v["state"], "failed");
    let reason = &v["reasons"][0];
    assert_eq!(reason["kind"], "check_failed");
    assert_eq!(reason["check"], "tests");
    assert_eq!(reason["tail"][0], "expected 3 got 4");
    let (code, log) = s.vc(&s.repo(), "home", &["logs", "HEAD", "tests"]);
    assert_eq!((code, log.as_str()), (0, "expected 3 got 4\n"));
    // `explain` is a command, so a lookup never treats it as a name.
    assert_eq!(s.vc(&s.repo(), "home", &["logs", "HEAD", "nope"]).0, 2);
}

/// A branch's state is its tip's; a name that could be a branch or a commit
/// is refused; main moving on is a heads-up that does not change the state.
#[test]
fn branches_report_their_tip_and_ambiguous_names_are_refused() {
    let s = setup("branch");
    commit_config(&s, PASSING);
    s.git(&["checkout", "-q", "-b", "feature"]);
    std::fs::write(s.repo().join("b.txt"), "b\n").unwrap();
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "feature"]);
    assert_eq!(s.vc(&s.repo(), "home", &[]).0, 0);
    s.git(&["checkout", "-q", "main"]);
    std::fs::write(s.repo().join("c.txt"), "c\n").unwrap();
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "main moves"]);
    let (code, text) = s.vc(&s.repo(), "home", &["feature", "--json"]);
    assert_eq!(code, 0, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["resolved_as"], "branch");
    assert_eq!(v["branch"]["base_moved_since_checked"], 1);
    assert_eq!(v["branch"]["merged_result_checked"], false);
    // The earlier commit on the branch was never run; only the tip counts.
    assert_eq!(v["branch"]["earlier"].as_array().unwrap().len(), 0);

    s.git(&["branch", "abcd"]);
    let (code, _) = s.vc(&s.repo(), "home", &["abcd"]);
    assert_eq!(code, 2);
    let (code, text) = s.vc(&s.repo(), "home", &["history", "feature"]);
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("landed with no evidence"), "{text}");
}

/// Full results pushed to the hidden ref are fetched by the lookup, so a
/// clone that never had the proof commit still finds and re-checks them.
#[test]
fn lookups_fetch_full_results_from_the_remote() {
    let (s, remote) = publishing_repo("lookup-fetch");
    let head = verified_head(&s, &s.repo());
    assert_eq!(s.vc(&s.repo(), "home", &["verify"]).0, 0);
    let clone = s.root.join("clone");
    let args = [
        "clone",
        "-q",
        remote.to_str().unwrap(),
        clone.to_str().unwrap(),
    ];
    assert!(s.run(&s.root, "other", "git", &args).status.success());
    let (code, text) = s.vc(&clone, "other", &[&head, "--offline"]);
    assert_eq!(code, 5, "{text}");
    let (code, text) = s.vc(&clone, "other", &[&head]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("refs/vibecheck/results/"), "{text}");
}

fn has_jj() -> bool {
    Command::new("jj")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// In a jj repo the working copy is the change: plain `vibecheck` records
/// the files on disk first, and refuses when jj leaves any out.
#[test]
fn jj_working_copy_is_recorded_before_it_is_checked() {
    if !has_jj() {
        eprintln!("jj is not installed; skipping");
        return;
    }
    let s = setup("jj");
    std::fs::write(s.repo().join(".gitignore"), ".vibecheck/\n").unwrap();
    commit_config(
        &s,
        "[[check]]\nid = \"feat\"\nkind = \"test\"\nrun = \"test -f feat.txt\"\nrequired = true\n",
    );
    let jj = |args: &[&str]| s.run(&s.repo(), "home", "jj", args);
    assert!(jj(&["git", "init", "--colocate"]).status.success());
    assert!(jj(&["new", "-m", "feature"]).status.success());
    // Never committed, only on disk: jj makes it part of the working copy.
    std::fs::write(s.repo().join("feat.txt"), "x\n").unwrap();
    let (code, text) = s.vc(&s.repo(), "home", &[]);
    assert_eq!(code, 0, "{text}");
    let (code, text) = s.vc(&s.repo(), "home", &["@", "--json"]);
    assert_eq!(code, 0, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    let change = v["jj"]["change_id"].as_str().unwrap().to_string();

    // Editing the change makes it new code: an earlier version's pass is
    // shown, and does not count.
    std::fs::write(s.repo().join("feat.txt"), "y\n").unwrap();
    let (code, text) = s.vc(&s.repo(), "home", &[&change[..8], "--json"]);
    assert_eq!(code, 5, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["earlier_versions"][0]["state"], "proven_here");
    assert_eq!(v["earlier_versions"][0]["counts"], false);

    // A file jj refuses to record means the commit is not what is on disk.
    std::fs::write(s.repo().join("big.bin"), vec![7u8; 2 * 1024 * 1024]).unwrap();
    let out = s.run(&s.repo(), "home", BIN, &[]);
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("left some files out"));
}

/// A repo that commits straight to main has `main` as the change itself. Plain
/// `vibecheck` then compares against origin/main, the new claim runs on the
/// old code, and its logs can be read; an edited claim log is CAN'T TELL.
#[test]
fn committing_on_main_still_shows_the_claim_against_upstream() {
    let s = claims_repo("claim-on-main");
    let remote = s.root.join("remote.git");
    let r = remote.to_str().unwrap();
    assert!(s
        .run(
            &s.root,
            "home",
            "git",
            &["init", "-q", "--bare", "-b", "main", r]
        )
        .status
        .success());
    s.git(&["checkout", "-q", "main"]);
    s.git(&["remote", "add", "origin", r]);
    s.git(&["push", "-q", "-u", "origin", "main"]);
    commit_all(
        &s,
        &[
            ("row.html", LINKED_ROW),
            ("claims.toml", LINK_CLAIM),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    let (code, text) = s.vc(&s.repo(), "home", &["--json"]);
    assert_eq!(code, 0, "{text}");
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["latest"]["claims"]["evidence"], "shown", "{text}");
    assert_eq!(v["latest"]["signer"]["trust"], "own");
    assert_eq!(v["warnings"].as_array().unwrap().len(), 0, "{text}");
    let (code, text) = s.vc(
        &s.repo(),
        "home",
        &["explain", "HEAD", "--claim", "names-link", "--json"],
    );
    assert_eq!(code, 0, "{text}");
    let (code, log) = s.vc(
        &s.repo(),
        "home",
        &["logs", "HEAD", "claims/before/names-link"],
    );
    assert_eq!(code, 0);
    assert!(log.contains("AssertionError"), "{log}");

    // Editing the claim's old-code log is caught like any other log.
    let head = verified_head(&s, &s.repo());
    let log = s
        .repo()
        .join(".vibecheck/out")
        .join(&head)
        .join("logs/claims/before/names-link.log");
    let original = std::fs::read(&log).unwrap();
    std::fs::write(&log, "AssertionError: trust me\n").unwrap();
    assert_eq!(s.vc(&s.repo(), "home", &[&head]).0, 7);
    std::fs::write(&log, original).unwrap();

    // A base that is the change itself fails (no claim is new then), and
    // explain says why the claim is not shown.
    let (code, _) = s.vc(&s.repo(), "home", &["--rerun", "--base", "main"]);
    assert_eq!(code, 1);
    let (code, text) = s.vc(
        &s.repo(),
        "home",
        &["explain", "HEAD", "--claim", "names-link", "--json"],
    );
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("base_is_the_change"), "{text}");
}

/// Records verify commits pass the core's own checker, the one the gate and
/// the audit pack use: signature, log hashes and recomputed outcome.
#[test]
fn committed_evidence_records_pass_the_shared_checker() {
    use vibecheck_core::evidence::{check, Outcome, RawRecord};
    let s = claims_repo("records-checked");
    commit_all(
        &s,
        &[
            ("row.html", LINKED_ROW),
            ("claims.toml", LINK_CLAIM),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 0, "{text}");
    let git = |args: &[&str]| s.run(&s.repo(), "home", "git", args).stdout;
    let listing = String::from_utf8(git(&[
        "ls-tree",
        "-r",
        "--name-only",
        "HEAD",
        ".vibecheck/evidence",
    ]))
    .unwrap();
    let record = listing
        .lines()
        .find(|p| p.ends_with("/record.json"))
        .unwrap();
    let dir = record.trim_end_matches("record.json");
    let mut logs = std::collections::BTreeMap::new();
    for log in listing
        .lines()
        .filter(|p| p.starts_with(dir) && p.ends_with(".log"))
    {
        logs.insert(
            log[dir.len()..].to_string(),
            git(&["show", &format!("HEAD:{log}")]),
        );
    }
    let mut raw = RawRecord {
        origin: record.into(),
        bytes: git(&["show", &format!("HEAD:{record}")]),
        logs,
        receipt: None,
    };
    let v = check(&raw, &[]).unwrap();
    assert_eq!(
        (v.outcome, v.strength.map(|s| s.as_str())),
        (Outcome::Holds, Some("shown"))
    );
    // An edited log is refused.
    raw.logs.values_mut().next().unwrap().push(b'x');
    assert!(check(&raw, &[]).is_err());
}

/// A kept claim with no depends_on is touched by every change; verify says
/// why. A claim that lists its paths, touched by the same change, is not named.
#[test]
fn a_claim_without_depends_on_is_named_when_a_change_touches_it() {
    let s = claims_repo("whole-tree-warning");
    let listed = LINK_CLAIM
        .replace("names-link", "listed-link")
        .replace("[claim.test]", "depends_on = [\"row.html\"]\n[claim.test]");
    let both = format!("{LINK_CLAIM}{}", listed.trim_start_matches("version = 0\n"));
    commit_all(
        &s,
        &[
            ("row.html", LINKED_ROW),
            ("claims.toml", &both),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 0, "{text}");
    s.git(&["checkout", "-q", "main"]);
    s.git(&["merge", "-q", "--ff-only", "feature"]);
    s.git(&["checkout", "-qb", "next"]);
    commit_all(
        &s,
        &[("row.html", "<a href=\"/collections/2\">Reading</a>\n")],
    );
    let out = s.run(
        &s.repo(),
        "home",
        BIN,
        &["verify", "--nothing-to-show", "x"],
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("claim names-link lists no depends_on"),
        "{err}"
    );
    assert!(!err.contains("claim listed-link lists"), "{err}");
}

/// Adding a record that is already committed says so and succeeds.
#[test]
fn evidence_add_of_a_stored_record_is_not_an_error() {
    let s = claims_repo("evidence-add-again");
    commit_all(
        &s,
        &[
            ("row.html", LINKED_ROW),
            ("claims.toml", LINK_CLAIM),
            ("tests/link.sh", LINK_TEST),
        ],
    );
    let (code, text) = s.vc(&s.repo(), "home", &["verify"]);
    assert_eq!(code, 0, "{text}");
    let listing = String::from_utf8(
        s.run(
            &s.repo(),
            "home",
            "git",
            &[
                "ls-tree",
                "-r",
                "--name-only",
                "HEAD",
                ".vibecheck/evidence",
            ],
        )
        .stdout,
    )
    .unwrap();
    let record = listing
        .lines()
        .find(|p| p.ends_with("/record.json"))
        .unwrap();
    let (code, text) = s.vc(&s.repo(), "home", &["evidence", "add", record]);
    assert!(
        code == 0 && text.contains("already stored"),
        "{code}: {text}"
    );
}
