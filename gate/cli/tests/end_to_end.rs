//! The real binary against a real git repo: write time, deploy time and
//! runtime, with deploy and rollback steps that only write files.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

use std::path::{Path, PathBuf};
use std::process::Command;

use vibecheck_gate_core::claims::parse;
use vibecheck_gate_core::testkit::{self as kit, At, Draft};

struct T {
    dir: PathBuf,
}

impl T {
    fn new(name: &str) -> T {
        let dir =
            std::env::temp_dir().join(format!("vibecheck-gate-e2e-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(dir.join("repo/src")).unwrap();
        let t = T { dir };
        t.git(&["init", "-q", "-b", "main"]);
        t.git(&["config", "user.email", "a@example.com"]);
        t.git(&["config", "user.name", "agent"]);
        t
    }
    fn repo(&self) -> PathBuf {
        self.dir.join("repo")
    }
    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(self.repo())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }
    fn write(&self, path: &str, bytes: &[u8]) {
        let p = self.repo().join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    fn commit(&self, msg: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
        self.git(&["rev-parse", "HEAD"])
    }
    fn gate(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(env!("CARGO_BIN_EXE_vibecheck-gate"))
            .arg("--state")
            .arg(self.dir.join("state"))
            .arg("--repo")
            .arg(self.repo())
            .args(args)
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        (out.status.code().unwrap(), text)
    }
    fn file(&self, name: &str, bytes: &[u8]) -> String {
        let p = self.dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p.to_string_lossy().to_string()
    }
    fn at(&self, commit: &str, claim: &vibecheck_gate_core::claims::Defined) -> At {
        let tree = self.git(&["rev-parse", &format!("{commit}^{{tree}}")]);
        let listing = self.git(&["ls-tree", "-r", "--full-tree", commit]);
        let files: Vec<_> = listing
            .lines()
            .map(|l| {
                let (meta, path) = l.split_once('\t').unwrap();
                let m: Vec<&str> = meta.split(' ').collect();
                vibecheck_gate_core::traits::Entry {
                    path: path.into(),
                    mode: m[0].into(),
                    oid: m[2].into(),
                }
            })
            .filter(|e| !e.path.starts_with(".vibecheck/"))
            .collect();
        At {
            commit: commit.into(),
            tree,
            deps: claim.deps_sha256(&files),
        }
    }
    fn add_evidence(&self, d: &Draft) {
        for (path, bytes) in kit::repo_files(d) {
            self.write(&path, &bytes);
        }
    }
}

const CLAIMS: &str = "version = 0\n[[claim]]\nid = \"greets\"\nsays = \"The greeting names the user.\"\ndepends_on = [\"src/greet.sh\"]\n[claim.test]\nrun = \"sh src/greet.sh\"\nfiles = [\"test/greet.test\"]\nfails_with = \"AssertionError\"\n";

fn countersigned(claim: &vibecheck_gate_core::claims::Defined, at: &At, passes: bool) -> Draft {
    let mut d = kit::test_draft(claim, at, passes);
    kit::sign_producer(&mut d, &kit::key(9));
    kit::countersign(&mut d, &kit::key(2), kit::RERUN);
    d
}

fn set_up(t: &T) -> (String, vibecheck_gate_core::claims::Defined) {
    let owner = t.dir.join("owner");
    assert_eq!(t.gate(&["keygen", &owner.to_string_lossy()]).0, 0);
    assert_eq!(
        t.gate(&["init", &owner.join("owner.pub").to_string_lossy()])
            .0,
        0
    );
    let policy = format!(
        "version = 0\nserial = 1\ntrust = \"countersigned\"\nledger_keys = [\"{}\"]\nrequire_bundle = false\nprotected = [\"claims.toml\"]\ncoverage = [\"src/**\"]\n",
        kit::public_b64(&kit::key(2))
    );
    let pfile = t.file("policy.toml", policy.as_bytes());
    let key = owner.join("owner.key").to_string_lossy().to_string();
    let (code, sig) = t.gate(&["sign-policy", &pfile, "--key", &key]);
    assert_eq!(code, 0, "{sig}");
    let sfile = t.file("policy.sig", sig.trim().as_bytes());
    let (code, out) = t.gate(&["policy", &pfile, &sfile]);
    assert_eq!(code, 0, "{out}");
    let claim = parse(CLAIMS.as_bytes()).unwrap().remove(0);
    t.write("claims.toml", CLAIMS.as_bytes());
    t.write("src/greet.sh", b"echo hello $USER\n");
    let c1 = t.commit("greet");
    let blob = t.git(&["rev-parse", &format!("{c1}:claims.toml")]);
    let item_file = format!("file claims.toml {blob}");
    let item_claim = format!("claim greets {}", claim.claim_sha256);
    let (code, approval) = t.gate(&["sign-approval", "--key", &key, &item_file, &item_claim]);
    assert_eq!(code, 0, "{approval}");
    let afile = t.file("approval.json", approval.trim().as_bytes());
    assert_eq!(t.gate(&["approve", &afile]).0, 0);
    (key, claim)
}

#[test]
fn write_deploy_and_runtime() {
    let t = T::new("flow");
    let (key, claim) = set_up(&t);
    let c1 = t.git(&["rev-parse", "HEAD"]);
    let deployed = t.dir.join("deployed");
    let deploy = format!("echo $VIBECHECK_GATE_COMMIT >> {}", deployed.display());

    // Write time: no evidence yet, so no.
    let (code, out) = t.gate(&["check"]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("[unproven]"), "{out}");

    // Self-signed evidence is not enough under a countersigned policy.
    let mut selfie = kit::test_draft(&claim, &t.at(&c1, &claim), true);
    kit::sign_producer(&mut selfie, &kit::key(9));
    t.add_evidence(&selfie);
    let e0 = t.commit("self-signed evidence");
    let (code, out) = t.gate(&["ship", &e0, "--deploy", &deploy]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("[weak]"), "{out}");
    assert!(!deployed.exists(), "a refused ship ran the deploy step");

    // Countersigned: it ships, and the deploy step runs once.
    t.add_evidence(&countersigned(&claim, &t.at(&c1, &claim), true));
    let e1 = t.commit("evidence");
    let (code, out) = t.gate(&["check", "--json"]);
    assert_eq!(code, 0, "{out}");
    let (code, out) = t.gate(&["ship", &e1, "--deploy", &deploy]);
    assert_eq!(code, 0, "{out}");
    assert_eq!(std::fs::read_to_string(&deployed).unwrap().trim(), e1);

    // A code change without new evidence: the old evidence is stale.
    t.write("src/greet.sh", b"echo hi\n");
    let c2 = t.commit("change greeting");
    let (code, out) = t.gate(&["ship", &c2, "--deploy", &deploy]);
    assert_eq!(code, 1, "{out}");
    assert!(
        out.contains("[stale]") || out.contains("[unproven]"),
        "{out}"
    );

    // An unclaimed file under src/ is refused by coverage.
    t.write("src/extra.sh", b"echo extra\n");
    t.add_evidence(&countersigned(&claim, &t.at(&c2, &claim), true));
    let c3 = t.commit("extra");
    let (code, out) = t.gate(&["check", &c3]);
    assert_eq!(code, 1);
    assert!(out.contains("no claim depends on it"), "{out}");
    t.git(&["rm", "-q", "src/extra.sh"]);
    let c4 = t.commit("drop extra");
    t.add_evidence(&countersigned(&claim, &t.at(&c4, &claim), true));
    let e4 = t.commit("evidence for c4");
    let (code, out) = t.gate(&["ship", &e4, "--deploy", &deploy]);
    assert_eq!(code, 0, "{out}");

    // Runtime: production sees the claim broken in e4; the gate rolls back to e1.
    let rolled = t.dir.join("rolled");
    let rollback = format!("echo $VIBECHECK_GATE_COMMIT > {}", rolled.display());
    let mut prod = kit::runtime_draft(&claim, &t.at(&e4, &claim), 3, 1);
    kit::sign_producer(&mut prod, &kit::key(3));
    let rec = t.dir.join("prod");
    std::fs::create_dir_all(&rec).unwrap();
    std::fs::write(rec.join("record.json"), kit::bytes(&prod.value)).unwrap();
    for (path, bytes) in &prod.logs {
        std::fs::create_dir_all(rec.join(path).parent().unwrap()).unwrap();
        std::fs::write(rec.join(path), bytes).unwrap();
    }
    let (code, out) = t.gate(&[
        "observe",
        &rec.join("record.json").to_string_lossy(),
        "--rollback",
        &rollback,
    ]);
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("rolled back to"), "{out}");
    assert_eq!(std::fs::read_to_string(&rolled).unwrap().trim(), e1);
    let (_, out) = t.gate(&["status"]);
    assert!(out.contains(&format!("live: {e1}")), "{out}");

    // The owner key is set once; an agent cannot swap it.
    let agent = t.dir.join("agent");
    t.gate(&["keygen", &agent.to_string_lossy()]);
    let (code, _) = t.gate(&["init", &agent.join("owner.pub").to_string_lossy()]);
    assert_eq!(code, 4);
    let _ = key;
    std::fs::remove_dir_all(&t.dir).ok();
}

/// Eight real processes ship eight different changes, all built on what
/// is live, at the same moment. Each would pass alone; only one may go
/// live, because the others no longer build on it once it has.
#[test]
fn concurrent_ships_take_turns() {
    let t = T::new("race");
    let (_, claim) = set_up(&t);
    let c1 = t.git(&["rev-parse", "HEAD"]);
    t.add_evidence(&countersigned(&claim, &t.at(&c1, &claim), true));
    let e1 = t.commit("evidence");
    assert_eq!(t.gate(&["ship", &e1, "--deploy", "true"]).0, 0);
    let mut heads = Vec::new();
    for i in 0..8 {
        t.git(&["checkout", "-q", "--detach", &e1]);
        t.write("src/greet.sh", format!("echo hello $USER {i}\n").as_bytes());
        let c = t.commit(&format!("agent {i}"));
        t.add_evidence(&countersigned(&claim, &t.at(&c, &claim), true));
        heads.push(t.commit(&format!("agent {i} evidence")));
    }
    let deployed = t.dir.join("deployed");
    let deploy = format!(
        "echo start $VIBECHECK_GATE_COMMIT >> {d}; sleep 0.2; echo end $VIBECHECK_GATE_COMMIT >> {d}",
        d = deployed.display()
    );
    let t = std::sync::Arc::new(t);
    let threads: Vec<_> = heads
        .iter()
        .map(|h| {
            let (t, h, deploy) = (t.clone(), h.clone(), deploy.clone());
            std::thread::spawn(move || t.gate(&["ship", &h, "--deploy", &deploy]).0)
        })
        .collect();
    let codes: Vec<i32> = threads.into_iter().map(|th| th.join().unwrap()).collect();
    assert_eq!(codes.iter().filter(|c| **c == 0).count(), 1, "{codes:?}");
    assert!(codes.iter().all(|c| *c == 0 || *c == 1), "{codes:?}");
    let log = std::fs::read_to_string(&deployed).unwrap();
    let lines: Vec<&str> = log.lines().collect();
    assert_eq!(
        lines.len(),
        2,
        "exactly one deploy ran, start to end: {log}"
    );
    let winner = heads
        .iter()
        .find(|h| lines[0] == format!("start {h}"))
        .unwrap();
    let (_, status) = t.gate(&["status"]);
    assert!(status.contains(&format!("live: {winner}")), "{status}");
    std::fs::remove_dir_all(&t.dir).ok();
}

#[test]
fn unapproved_claim_edit_and_bundle_requirement() {
    let t = T::new("edit");
    let (key, claim) = set_up(&t);
    let c1 = t.git(&["rev-parse", "HEAD"]);
    t.add_evidence(&countersigned(&claim, &t.at(&c1, &claim), true));
    let e1 = t.commit("evidence");
    assert_eq!(t.gate(&["ship", &e1, "--deploy", "true"]).0, 0);
    // The agent narrows its claim to dodge its test: protected and unapproved.
    t.write(
        "claims.toml",
        CLAIMS.replace("src/greet.sh\"]", "README\"]").as_bytes(),
    );
    let c2 = t.commit("narrow");
    let (code, out) = t.gate(&["check", &c2]);
    assert_eq!(code, 1);
    assert!(
        out.contains("protected") && out.contains("owner has not approved"),
        "{out}"
    );
    // A newer policy that needs a run bundle; there is none.
    let policy = format!(
        "version = 0\nserial = 2\ntrust = \"countersigned\"\nledger_keys = [\"{}\"]\n",
        kit::public_b64(&kit::key(2))
    );
    let pfile = t.file("policy2.toml", policy.as_bytes());
    let (_, sig) = t.gate(&["sign-policy", &pfile, "--key", &key]);
    let sfile = t.file("policy2.sig", sig.trim().as_bytes());
    assert_eq!(t.gate(&["policy", &pfile, &sfile]).0, 0);
    let (code, out) = t.gate(&["check", &e1]);
    assert_eq!(code, 1);
    assert!(out.contains("no run bundle"), "{out}");
    // The old, looser policy cannot come back.
    let old = t.dir.join("policy.toml").to_string_lossy().to_string();
    let old_sig = t.dir.join("policy.sig").to_string_lossy().to_string();
    assert_ne!(t.gate(&["policy", &old, &old_sig]).0, 0);
    std::fs::remove_dir_all(Path::new(&t.dir)).ok();
}
