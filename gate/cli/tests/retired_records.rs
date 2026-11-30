//! Claim `gate-ships-a-retired-record-only-with-a-reason-and-approval`
//! (claims.toml). Kept in its own file so vibecheck can copy it onto the old
//! code and see it fail there.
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

fn setup(t: &T) -> PathBuf {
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
    key
}

fn approve(t: &T, key: &std::path::Path, item: &str) {
    let (code, approval) = t.gate(&["sign-approval", "--key", &key.to_string_lossy(), item]);
    assert_eq!(code, 0, "{approval}");
    let file = t.0.join("approval.json");
    std::fs::write(&file, approval.as_bytes()).unwrap();
    assert_eq!(t.gate(&["approve", &file.to_string_lossy()]).0, 0);
}

fn entries(t: &T, commit: &str) -> Vec<Entry> {
    t.git(&["ls-tree", "-r", "--full-tree", commit])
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
        .collect()
}

#[test]
fn a_record_leaves_the_evidence_folder_only_by_retiring_it_with_approval() {
    let t = T(std::env::temp_dir().join(format!("vibecheck-gate-retire-{}", std::process::id())));
    let key = setup(&t);
    let c0 = t.write(&[
        ("claims.toml".to_string(), CLAIMS.as_bytes().to_vec()),
        ("src/greet.sh".to_string(), b"echo hello $USER\n".to_vec()),
    ]);
    let claim = parse(CLAIMS.as_bytes()).unwrap().remove(0);
    let at = At {
        commit: c0.clone(),
        tree: t.git(&["rev-parse", &format!("{c0}^{{tree}}")]),
        deps: claim.deps_sha256(&entries(&t, &c0)),
    };
    approve(&t, &key, &format!("claim greets {}", claim.claim_sha256));
    // Two holding records: one stays, one is retired later.
    let mut keep = kit::test_draft(&claim, &at, true);
    kit::sign_producer(&mut keep, &kit::key(9));
    let mut old = kit::test_draft(&claim, &at, true);
    kit::sign_producer(&mut old, &kit::key(8));
    let old_files = kit::repo_files(&old);
    let mut files = kit::repo_files(&keep);
    files.extend(old_files.clone());
    let c1 = t.write(&files);
    let (code, out) = t.gate(&["ship", &c1, "--deploy", "true"]);
    assert_eq!(code, 0, "control: the first change should ship: {out}");
    let record = old_files
        .iter()
        .find(|(p, _)| p.ends_with("/record.json"))
        .unwrap();
    let dir = record.0.trim_end_matches("/record.json").to_string();
    let sha = dir.rsplit('/').next().unwrap().to_string();
    let moved = dir.replace(".vibecheck/evidence/", ".vibecheck/retired/");

    // Deleting a live record is refused, as before.
    t.git(&["checkout", "-q", "-b", "drop"]);
    t.git(&["rm", "-rq", &dir]);
    t.git(&["commit", "-qm", "drop"]);
    let (code, out) = t.gate(&["check"]);
    assert!(
        code == 1 && out.contains("was removed or edited"),
        "CLAIM-FAILED: deleting a live record was allowed: {out}"
    );

    // Moved to the retired folder without a reason: refused too.
    t.git(&["checkout", "-q", &c1]);
    t.git(&["checkout", "-q", "-b", "retire"]);
    std::fs::create_dir_all(t.0.join("repo").join(&moved).parent().unwrap()).unwrap();
    t.git(&["mv", &dir, &moved]);
    t.git(&["commit", "-qm", "retire without a reason"]);
    let (code, out) = t.gate(&["check"]);
    assert!(
        code == 1 && out.contains("was removed or edited"),
        "CLAIM-FAILED: a record retired without a reason was allowed: {out}"
    );

    // With a reason it waits for the owner, and is flagged.
    let c2 = t.write(&[(format!("{moved}/retired.txt"), b"replaced\n".to_vec())]);
    let (code, out) = t.gate(&["check"]);
    assert!(
        code == 1 && out.contains("owner has not approved") && out.contains("replaced"),
        "CLAIM-FAILED: a retirement shipped without the owner's approval: {out}"
    );
    approve(&t, &key, &format!("retire-record greets {sha}"));
    let (code, out) = t.gate(&["ship", &c2, "--deploy", "true"]);
    assert!(
        code == 0 && out.contains("was retired"),
        "CLAIM-FAILED: an approved retirement did not ship, or was not flagged: {out}"
    );

    // A retired record must stay: deleting it later is refused.
    t.git(&["rm", "-rq", &moved]);
    t.git(&["commit", "-qm", "drop the retired record"]);
    let (code, out) = t.gate(&["check"]);
    assert!(
        code == 1 && out.contains("was removed or edited"),
        "CLAIM-FAILED: a retired record was deleted: {out}"
    );
    std::fs::remove_dir_all(&t.0).ok();
}
