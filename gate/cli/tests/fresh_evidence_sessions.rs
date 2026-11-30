//! Claim `fresh-evidence-from-verified-sessions-clears-old-cases-only`
//! (claims.toml). Kept in its
//! own file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::path::PathBuf;
use std::process::Command;

use vibecheck_gate_core::claims::{parse, Defined};
use vibecheck_gate_core::testkit::{self as kit, At, Draft};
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
/// Extra evidence for the claim: given the claim, where it is, and the
/// commit the run bundle used as its base.
type Extra = fn(&Defined, &At, &str) -> Vec<Draft>;

fn check_with(name: &str, touched: &[&str], extra: Extra) -> (i32, String) {
    let t = T(std::env::temp_dir().join(format!(
        "vibecheck-gate-sessions-{name}-{}",
        std::process::id()
    )));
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
        format!(
            "version = 0\nserial = 1\ntrust = \"self-signed\"\nledger_keys = [\"{}\"]\nrequire_bundle = false\n",
            kit::public_b64(&kit::key(2))
        ),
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
    for mut e in extra(&claim, &at, &c1) {
        kit::sign_producer(&mut e, &kit::key(9));
        evidence.extend(kit::repo_files(&e));
    }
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

fn none(_: &Defined, _: &At, _: &str) -> Vec<Draft> {
    Vec::new()
}

/// A new test case for the change: it failed on the run's base and passes here.
fn shown_on_base(c: &Defined, at: &At, base: &str) -> Vec<Draft> {
    let mut d = kit::shown_draft(c, at);
    d.value["subject"]["base_commit"] = base.into();
    vec![d]
}

/// The same, but shown against some other, older code.
fn shown_elsewhere(c: &Defined, at: &At, _: &str) -> Vec<Draft> {
    shown_on_base(c, at, &"0".repeat(40))
}

/// A review whose deliberate breaks, all caught, are in `path`, from two
/// verified sessions under the pinned ledger, key(2).
fn review_in(c: &Defined, at: &At, path: &str) -> Vec<Draft> {
    // 40 breaks, the reviewer's default: one log each, more than 16.
    let mut d = kit::review_draft(c, at, 40, 0);
    for m in d.value["body"]["mutants"].as_array_mut().unwrap() {
        m["path"] = path.into();
    }
    vec![kit::with_verified_sessions(d, at, &kit::key(2))]
}

/// The same review of the changed file, with session names the reviewer
/// wrote itself and nothing to verify them.
fn self_named_review(c: &Defined, at: &At, _: &str) -> Vec<Draft> {
    let mut d = kit::review_draft(c, at, 40, 0);
    for m in d.value["body"]["mutants"].as_array_mut().unwrap() {
        m["path"] = "src/greet.sh".into();
    }
    vec![d]
}

fn review_of_changed_file(c: &Defined, at: &At, _: &str) -> Vec<Draft> {
    review_in(c, at, "src/greet.sh")
}

fn review_of_other_file(c: &Defined, at: &At, _: &str) -> Vec<Draft> {
    review_in(c, at, "src/other.sh")
}

/// The one claim's state, from `check --json`.
fn state(out: &str) -> &'static str {
    [
        "old_cases_only",
        "holds",
        "weak",
        "broken",
        "stale",
        "unproven",
    ]
    .into_iter()
    .find(|s| out.contains(&format!("\"state\": \"{s}\"")))
    .unwrap_or("none")
}

#[test]
fn fresh_evidence_from_verified_sessions_clears_old_cases_only() {
    let touched: &[&str] = &["src/greet.sh"];
    // Control: only the claim's old test vouches for it.
    let (code, out) = check_with("control", touched, none);
    assert!(
        code != 0 && state(&out) == "old_cases_only",
        "control: {out}"
    );

    // Self-named sessions say nothing about who reviewed.
    let (code, out) = check_with("self-named", touched, self_named_review);
    assert!(
        code != 0 && state(&out) == "old_cases_only",
        "CLAIM-FAILED: a review with self-named sessions cleared it:\n{out}"
    );

    let (code, out) = check_with("shown", touched, shown_on_base);
    assert!(
        code == 0 && state(&out) == "holds",
        "CLAIM-FAILED: a new test shown against the change's base did not clear it:\n{out}"
    );
    let (code, out) = check_with("review", touched, review_of_changed_file);
    assert!(
        code == 0 && state(&out) == "holds" && out.contains("deliberate breaks the review tried"),
        "CLAIM-FAILED: a review that caught every break in the changed file did not clear it:\n{out}"
    );

    // Evidence that is not about this change leaves it flagged.
    let (code, out) = check_with("elsewhere", touched, shown_elsewhere);
    assert!(
        code != 0 && state(&out) == "old_cases_only",
        "CLAIM-FAILED: a test shown against other code cleared it:\n{out}"
    );
    let (code, out) = check_with("other-file", touched, review_of_other_file);
    assert!(
        code != 0 && state(&out) == "old_cases_only",
        "CLAIM-FAILED: a review of a file the change did not touch cleared it:\n{out}"
    );
}
