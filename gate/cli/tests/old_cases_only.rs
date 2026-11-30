//! Claim `gate-old-cases-only-is-not-ready` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::path::PathBuf;
use std::process::Command;

use vibecheck_gate_core::claims::parse;
use vibecheck_gate_core::testkit::{self as kit, At};
use vibecheck_gate_core::traits::Entry;

const CLAIMS: &str = "version = 0\n[[claim]]\nid = \"greets\"\nsays = \"The greeting names the user.\"\ndepends_on = [\"src/greet.sh\"]\n[claim.test]\nrun = \"sh src/greet.sh\"\nfiles = [\"test/greet.test\"]\nfails_with = \"AssertionError\"\n";

struct T(PathBuf);

impl T {
    fn run(&self, program: &str, args: &[&str]) -> (i32, String) {
        let mut c = Command::new(program);
        if program == "git" {
            c.arg("-C").arg(self.0.join("repo"));
        } else {
            c.arg("--state")
                .arg(self.0.join("state"))
                .arg("--repo")
                .arg(self.0.join("repo"));
        }
        let out = c.args(args).output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap(), text.trim().to_string())
    }
    fn git(&self, args: &[&str]) -> String {
        let (code, out) = self.run("git", args);
        assert_eq!(code, 0, "git {args:?}: {out}");
        out
    }
    fn gate(&self, args: &[&str]) -> (i32, String) {
        self.run(env!("CARGO_BIN_EXE_vibecheck-gate"), args)
    }
    fn write(&self, files: &[(String, Vec<u8>)]) -> String {
        for (path, bytes) in files {
            let p = self.0.join("repo").join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, bytes).unwrap();
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "x"]);
        self.git(&["rev-parse", "HEAD"])
    }
}

/// A repo whose one claim has passing, trusted test evidence at its code,
/// plus a run bundle with `touched` for that claim. Returns what
/// `vibecheck-gate check --json` says, and its exit code.
fn check_with(name: &str, touched: &[&str]) -> (i32, String) {
    let t =
        T(std::env::temp_dir().join(format!("vibecheck-gate-old-{name}-{}", std::process::id())));
    std::fs::remove_dir_all(&t.0).ok();
    std::fs::create_dir_all(t.0.join("repo")).unwrap();
    t.git(&["init", "-q", "-b", "main"]);
    t.git(&["config", "user.email", "a@example.com"]);
    t.git(&["config", "user.name", "agent"]);
    let owner = t.0.join("owner");
    assert_eq!(t.gate(&["keygen", &owner.to_string_lossy()]).0, 0);
    let (code, out) = t.gate(&["init", &owner.join("owner.pub").to_string_lossy()]);
    assert_eq!(code, 0, "{out}");
    let policy = t.0.join("policy.toml");
    std::fs::write(
        &policy,
        "version = 0\nserial = 1\ntrust = \"self-signed\"\nrequire_bundle = false\n",
    )
    .unwrap();
    let key = owner.join("owner.key");
    let (code, sig) = t.gate(&[
        "sign-policy",
        &policy.to_string_lossy(),
        "--key",
        &key.to_string_lossy(),
    ]);
    assert_eq!(code, 0, "{sig}");
    let sig_file = t.0.join("policy.sig");
    std::fs::write(&sig_file, sig.as_bytes()).unwrap();
    let (code, out) = t.gate(&[
        "policy",
        &policy.to_string_lossy(),
        &sig_file.to_string_lossy(),
    ]);
    assert_eq!(code, 0, "{out}");

    let code_files = vec![
        ("claims.toml".to_string(), CLAIMS.as_bytes().to_vec()),
        ("src/greet.sh".to_string(), b"echo hello $USER\n".to_vec()),
    ];
    let c1 = t.write(&code_files);
    let tree = t.git(&["rev-parse", &format!("{c1}^{{tree}}")]);
    let files: Vec<Entry> = t
        .git(&["ls-tree", "-r", "--full-tree", &c1])
        .lines()
        .map(|l| {
            let (meta, path) = l.split_once('\t').unwrap();
            let m: Vec<&str> = meta.split(' ').collect();
            Entry {
                path: path.into(),
                mode: m[0].into(),
                oid: m[2].into(),
            }
        })
        .collect();
    let claim = parse(CLAIMS.as_bytes()).unwrap().remove(0);
    let at = At {
        commit: c1.clone(),
        tree: tree.clone(),
        deps: claim.deps_sha256(&files),
    };
    // The owner approves the new claim, as a person would.
    let item = format!("claim greets {}", claim.claim_sha256);
    let (code, approval) = t.gate(&["sign-approval", "--key", &key.to_string_lossy(), &item]);
    assert_eq!(code, 0, "{approval}");
    let approval_file = t.0.join("approval.json");
    std::fs::write(&approval_file, approval.as_bytes()).unwrap();
    assert_eq!(t.gate(&["approve", &approval_file.to_string_lossy()]).0, 0);
    let mut d = kit::test_draft(&claim, &at, true);
    kit::sign_producer(&mut d, &kit::key(9));
    let mut evidence = kit::repo_files(&d);
    evidence.extend(kit::run_bundle(
        &c1,
        &tree,
        &[("greets", touched)],
        &kit::key(7),
    ));
    t.write(&evidence);
    let r = t.gate(&["check", "--json"]);
    std::fs::remove_dir_all(&t.0).ok();
    r
}

#[test]
fn a_claim_holding_for_old_cases_only_is_not_ready() {
    // Control: the bundle says the change did not touch the claim's code.
    let (code, out) = check_with("clean", &[]);
    assert_eq!(code, 0, "the control should ship: {out}");

    let (code, out) = check_with("touched", &["src/greet.sh"]);
    assert_ne!(
        code, 0,
        "CLAIM-FAILED: a claim that held only for its old cases counted as ready:\n{out}"
    );
    assert!(
        out.contains("\"state\": \"old_cases_only\""),
        "CLAIM-FAILED: the claim was not shown as old_cases_only:\n{out}"
    );
    assert!(
        out.contains("only the claim's existing test cases ran"),
        "CLAIM-FAILED: the reasons did not say only its old cases were tested:\n{out}"
    );
}
