//! Claim `comparison-records-pass-core-checker` (claims.toml). Kept in its
//! own file so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;
use vibecheck_core::evidence::{check, RawRecord};
use vibecheck_core::keys::{encode_public_key, encode_signing_key, signing_key_from_seed};

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck-behavior");

struct Repo {
    dir: PathBuf,
}

impl Repo {
    fn new(name: &str) -> Repo {
        let dir = std::env::temp_dir().join(format!("vb-test-{name}-{}", std::process::id()));
        fs::remove_dir_all(&dir).ok();
        fs::create_dir_all(&dir).unwrap();
        let r = Repo { dir };
        r.git(&["init", "-q", "-b", "main"]);
        r.git(&["config", "user.email", "t@example.com"]);
        r.git(&["config", "user.name", "t"]);
        r
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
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

    fn write(&self, path: &str, text: &str) {
        let p = self.dir.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, text).unwrap();
        if path.ends_with(".sh") {
            Command::new("chmod").arg("+x").arg(&p).status().unwrap();
        }
    }

    fn commit(&self, msg: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Runs a comparison and returns its exit code and comparison.json.
    fn compare(&self, base: &str) -> (i32, Value, PathBuf) {
        let out = self.dir.with_extension("out");
        let run = Command::new(BIN)
            .args(["compare", "--base", base, "--out"])
            .arg(&out)
            .current_dir(&self.dir)
            .env("VIBECHECK_SESSION", "test")
            .env("XDG_CONFIG_HOME", self.dir.with_extension("cfg"))
            .output()
            .unwrap();
        let stderr = String::from_utf8_lossy(&run.stderr).to_string();
        let text = fs::read_to_string(out.join("comparison.json"))
            .unwrap_or_else(|_| panic!("no comparison: {stderr}"));
        (
            run.status.code().unwrap(),
            serde_json::from_str(&text).unwrap(),
            out,
        )
    }
}

impl Drop for Repo {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).ok();
        fs::remove_dir_all(self.dir.with_extension("out")).ok();
        fs::remove_dir_all(self.dir.with_extension("cfg")).ok();
    }
}

/// The program: prints the input's n, its double, and a label.
const PROGRAM: &str = "#!/bin/sh\nn=$(sed 's/.*\"n\":\\(-*[0-9]*\\).*/\\1/' \"$1\")\nlabel=small\n[ \"$n\" -gt 500 ] && label=big\nprintf '{\"n\":%s,\"double\":%s,\"label\":\"%s\"}\\n' \"$n\" $((n * 2)) \"$label\"\n";

const CONFIG: &str = r#"version = 0
[env]
pass = ["PATH"]
[harness]
run = "./prog.sh \"$VIBECHECK_BEHAVIOR_INPUT\""
[[inputs]]
kind = "generate"
name = "numbers"
count = 150
seed = 1
template = { n = { int = [0, 1000] } }
[[category]]
name = "label"
paths = ["stdout.label"]
"#;

#[test]
fn comparison_records_are_signed_so_the_core_checker_accepts_them() {
    let r = Repo::new("records-core");
    r.write("prog.sh", PROGRAM);
    r.write("behavior.toml", CONFIG);
    let base = r.commit("base");
    r.write("prog.sh", &PROGRAM.replace("-gt 500", "-gt 600"));
    r.write(
        "claims.toml",
        "version = 0\n[[claim]]\nid = \"threshold\"\nsays = \"Numbers above 600 are big.\"\n[claim.compare]\ndeclared = [\"label\"]\n",
    );
    r.commit("move the threshold, declared");
    let machine = signing_key_from_seed([9; 32]);
    let cfg = r.dir.with_extension("cfg").join("vibecheck");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("signing_key"), encode_signing_key(&machine)).unwrap();

    let (code, _, out) = r.compare(&base);
    assert_eq!(code, 0, "the comparison should hold");
    let dir = out.join("evidence/threshold");
    let bytes = fs::read(dir.join("record.json")).unwrap();
    let mut logs = BTreeMap::new();
    for name in ["comparison.json", "observations.jsonl"] {
        logs.insert(name.to_string(), fs::read(dir.join(name)).unwrap());
    }
    let raw = RawRecord {
        origin: "test".into(),
        bytes: bytes.clone(),
        logs,
        receipt: None,
    };
    let valid = check(&raw, &[])
        .unwrap_or_else(|e| panic!("CLAIM-FAILED: the core's checker refused the record: {e}"));
    assert_eq!(
        valid.outcome.as_str(),
        "holds",
        "CLAIM-FAILED: the record does not hold"
    );
    let v: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(
        v["signature"]["public_key"].as_str().map(str::trim),
        Some(encode_public_key(&machine.verifying_key()).trim()),
        "CLAIM-FAILED: the record is not signed by this machine's vibecheck key"
    );
}
