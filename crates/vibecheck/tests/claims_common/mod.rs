//! A scratch repo for the claim tests in their own files (claims.toml), so
//! vibecheck can copy them onto the old code and see them fail there.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use, dead_code)]
use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");

pub struct Repo {
    root: PathBuf,
}

impl Repo {
    /// A repo on `main` with `files` and a passing check, then a branch
    /// `feature`, ready for a change.
    pub fn new(name: &str, files: &[(&str, &str)]) -> Repo {
        let root =
            std::env::temp_dir().join(format!("vibecheck-claim-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("repo")).unwrap();
        let r = Repo { root };
        r.git(&["init", "-q", "-b", "main", "."]);
        r.write(&[("a.txt", "a\n")]);
        r.git(&["add", "-A"]);
        r.git(&["commit", "-qm", "init"]);
        assert_eq!(r.vc(&["init"]).0, 0);
        let config = "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"ok\"\n\
                      kind = \"test\"\nrun = \"echo ok\"\nrequired = true\n";
        r.commit(&[("vibecheck.toml", config)]);
        r.commit(files);
        r.git(&["checkout", "-qb", "feature"]);
        r
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args)
            .current_dir(self.repo())
            .env("HOME", self.root.join("home"))
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_CACHE_HOME")
            .env_remove("VIBECHECK_LEDGER_TOKEN")
            .env_remove("GH_TOKEN")
            .env_remove("GITHUB_TOKEN")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t");
        c
    }

    pub fn git(&self, args: &[&str]) {
        let out = self.command("git", args).output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    pub fn write(&self, files: &[(&str, &str)]) {
        for (path, text) in files {
            let p = self.repo().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
    }

    /// Makes a tracked file executable and amends the last commit with it.
    pub fn make_executable(&self, path: &str) {
        use std::os::unix::fs::PermissionsExt;
        let p = self.repo().join(path);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--amend", "--no-edit"]);
    }

    pub fn commit(&self, files: &[(&str, &str)]) {
        self.write(files);
        self.git(&["add", "-A"]);
        self.git(&["commit", "-qm", "change"]);
    }

    /// Git's stdout.
    pub fn out(&self, args: &[&str]) -> String {
        let out = self.command("git", args).output().unwrap();
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    /// A file's bytes at HEAD.
    pub fn show(&self, path: &str) -> Vec<u8> {
        let out = self
            .command("git", &["show", &format!("HEAD:{path}")])
            .output()
            .unwrap();
        assert!(out.status.success(), "git show {path}");
        out.stdout
    }

    pub fn read(&self, path: &str) -> String {
        std::fs::read_to_string(self.repo().join(path)).unwrap()
    }

    /// The scratch HOME, where vibecheck keeps its config.
    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// Exit code and stdout, with stderr after it for failure messages.
    pub fn vc(&self, args: &[&str]) -> (i32, String) {
        self.vc_env(args, &[])
    }

    /// `vc` with extra environment variables.
    pub fn vc_env(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, String) {
        let mut c = self.command(BIN, args);
        for (k, v) in env {
            c.env(k, v);
        }
        let out = c.output().unwrap();
        let text = format!(
            "{}\n--- stderr ---\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap(), text)
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Checks `row.html` for a link, printing an assertion failure when there is none.
pub const LINK_TEST: &str =
    "grep -q href row.html || { echo 'AssertionError: no link in row'; exit 1; }\n";

pub fn link_claim(run: &str) -> String {
    format!(
        "version = 0\n[[claim]]\nid = \"names-link\"\n\
         says = \"Each collection name links to its collection.\"\n\
         [claim.test]\nrun = \"{run}\"\nfiles = [\"tests/link.sh\"]\nfails_with = \"AssertionError\"\n"
    )
}
