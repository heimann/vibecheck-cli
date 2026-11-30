//! End to end: a throwaway git repo whose "program" is a shell script, an old
//! and a new commit, and the real binary comparing them.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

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
            // No vibecheck key here, whatever the machine has.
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

/// A vibecheck signing key, as `vibecheck init` writes it.
const MACHINE_KEY: &str = "CQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQk=";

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

fn counts(v: &Value) -> &Value {
    &v["counts"]
}

/// The n of every input that ran, read from the comparison itself.
fn ns(v: &Value) -> Vec<i64> {
    v["results"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let input: Value = serde_json::from_str(r["input"].as_str().unwrap()).unwrap();
            input["n"].as_i64().unwrap()
        })
        .collect()
}

/// Inputs whose label moves when the threshold goes from 500 to 600.
fn moved(v: &Value) -> usize {
    ns(v).iter().filter(|n| (501..=600).contains(*n)).count()
}

fn base_repo(name: &str) -> (Repo, String) {
    let r = Repo::new(name);
    r.write("prog.sh", PROGRAM);
    r.write("behavior.toml", CONFIG);
    let base = r.commit("base");
    (r, base)
}

#[test]
fn an_undeclared_change_is_a_finding() {
    let (r, base) = base_repo("undeclared");
    r.write("prog.sh", &PROGRAM.replace("-gt 500", "-gt 600"));
    r.commit("move the threshold, saying nothing");
    let (code, v, out) = r.compare(&base);
    assert_eq!(code, 1);
    let c = counts(&v);
    let total = ns(&v).len();
    assert!(total > 100 && total <= 150, "{total}");
    assert!(moved(&v) > 0);
    // Exactly the inputs with n in 501..=600 change label.
    assert_eq!(c["with_findings"], moved(&v));
    assert_eq!(c["same"], total - moved(&v));
    let finding = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| !r["differences"].as_array().unwrap().is_empty())
        .unwrap();
    assert_eq!(finding["differences"][0]["path"], "stdout.label");
    assert_eq!(finding["differences"][0]["judged"], "undeclared");
    assert!(fs::read_to_string(out.join("report.md"))
        .unwrap()
        .contains("Findings"));
}

#[test]
fn a_declared_change_is_evidence_and_anything_else_still_a_finding() {
    let (r, base) = base_repo("declared");
    r.write("prog.sh", &PROGRAM.replace("-gt 500", "-gt 600"));
    r.write(
        "claims.toml",
        "version = 0\n[[claim]]\nid = \"threshold\"\nsays = \"Numbers above 60 are big.\"\n[claim.compare]\ndeclared = [\"label\"]\n",
    );
    r.commit("move the threshold, declared");
    let (code, v, out) = r.compare(&base);
    assert_eq!(code, 0, "{v}");
    assert_eq!(counts(&v)["only_declared_differences"], moved(&v));
    let record: Value = serde_json::from_str(
        &fs::read_to_string(out.join("evidence/threshold/record.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(record["outcome"], "holds");
    assert_eq!(record["strength"], "shown_broadly");
    assert_eq!(record["body"]["inputs"], ns(&v).len());
    // The contract's body, and nothing else: readers reject unknown fields.
    let keys: Vec<&String> = record["body"].as_object().unwrap().keys().collect();
    assert_eq!(keys, ["called", "differences", "inputs"]);
    let diffs = record["body"]["differences"].as_array().unwrap();
    assert_eq!(diffs.len(), moved(&v));
    assert!(diffs
        .iter()
        .all(|d| d["declared"] == true && d["category"] == "label"));
    assert!(
        record.get("signature").is_none(),
        "with no vibecheck key the record is left unsigned"
    );

    // With this machine's vibecheck key, the record is signed, so
    // vibecheck evidence add can store it.
    let cfg = r.dir.with_extension("cfg").join("vibecheck");
    fs::create_dir_all(&cfg).unwrap();
    fs::write(cfg.join("signing_key"), format!("{MACHINE_KEY}\n")).unwrap();
    let (code, _, out) = r.compare(&base);
    assert_eq!(code, 0);
    let record: Value = serde_json::from_str(
        &fs::read_to_string(out.join("evidence/threshold/record.json")).unwrap(),
    )
    .unwrap();
    assert!(
        record["signature"]["public_key"].is_string(),
        "CLAIM-FAILED: with a vibecheck key the comparison record is still unsigned"
    );
    fs::remove_dir_all(r.dir.with_extension("cfg")).unwrap();

    // The same claim does not excuse a change to another part of the output.
    r.write(
        "prog.sh",
        &PROGRAM
            .replace("-gt 500", "-gt 600")
            .replace("$((n * 2))", "$((n * 2 + 1))"),
    );
    r.commit("also change double");
    let (code, v, out) = r.compare(&base);
    assert_eq!(code, 1);
    assert_eq!(counts(&v)["with_findings"], ns(&v).len());
    let record: Value = serde_json::from_str(
        &fs::read_to_string(out.join("evidence/threshold/record.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(record["outcome"], "broken");
}

#[test]
fn a_claim_already_at_the_base_cannot_excuse_a_new_difference() {
    let r = Repo::new("oldclaim");
    r.write("prog.sh", PROGRAM);
    r.write("behavior.toml", CONFIG);
    r.write("claims.toml", "version = 0\n[[claim]]\nid = \"anything\"\nsays = \"Output may change.\"\n[claim.compare]\ndeclared = [\"stdout\", \"label\"]\n");
    let base = r.commit("base with a broad claim");
    r.write("prog.sh", &PROGRAM.replace("-gt 500", "-gt 600"));
    r.commit("change");
    let (code, v, _) = r.compare(&base);
    assert_eq!(code, 1);
    assert_eq!(counts(&v)["with_findings"], moved(&v));
}

#[test]
fn noise_is_cant_tell_until_a_rule_with_a_reason_handles_it() {
    let r = Repo::new("noise");
    // Prints its input's n and the time it ran.
    let noisy = "#!/bin/sh\nn=$(sed 's/.*\"n\":\\([0-9]*\\).*/\\1/' \"$1\")\nprintf '{\"n\":%s,\"at\":\"%s\"}\\n' \"$n\" \"$(date -u +%Y-%m-%dT%H:%M:%S.%NZ)\"\n";
    assert_ne!(noisy, PROGRAM);
    r.write("prog.sh", noisy);
    r.write("behavior.toml", CONFIG);
    let base = r.commit("base");
    r.write("README", "a change that does nothing\n");
    r.commit("no-op");
    let (code, v, _) = r.compare(&base);
    assert_eq!(code, 5, "noise must not read as the same: {}", counts(&v));
    assert_eq!(
        v["results"][0]["noisy_paths"],
        serde_json::json!(["stdout.at"])
    );
    assert_eq!(counts(&v)["noisy"], ns(&v).len());
    assert_eq!(counts(&v)["same"], 0);
    assert_eq!(counts(&v)["fully_compared"], 0);

    let masked = format!("{CONFIG}[[normalize]]\npath = \"stdout.at\"\naction = \"mask\"\nmasks = [\"timestamp\"]\nreason = \"the clock\"\n");
    r.write("behavior.toml", &masked);
    let base = r.commit("mask the clock");
    r.write("README", "again\n");
    r.commit("no-op 2");
    let (code, v, _) = r.compare(&base);
    assert_eq!(code, 0, "{}", v["results"][0]);
    assert_eq!(v["results"][0]["differences"], serde_json::json!([]));
    assert_eq!(counts(&v)["same"], ns(&v).len());
}

#[test]
fn inputs_that_did_not_run_are_never_counted_as_the_same() {
    let (r, base) = base_repo("crash");
    // The new code hangs on some inputs; the old code is fine.
    let hang = PROGRAM.replace(
        "label=small\n",
        "label=small\n[ \"$n\" -eq 7 ] && sleep 30\n",
    );
    r.write("prog.sh", &hang);
    r.write("seven.jsonl", "{\"n\": 7}\n");
    let with_seven =
        format!("{CONFIG}[[inputs]]\nkind = \"file\"\nname = \"seven\"\npath = \"seven.jsonl\"\n");
    r.write(
        "behavior.toml",
        &with_seven.replace("[harness]\n", "[harness]\ntimeout_secs = 1\n"),
    );
    r.commit("hang on 7");
    let (code, v, _) = r.compare(&base);
    // A timeout on one side only is a difference in behavior, not a pass.
    assert_eq!(code, 1, "{}", counts(&v));
    let seven = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["input"] == "{\"n\":7}")
        .unwrap();
    assert_eq!(
        seven["differences"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|d| d["path"] == "exit")
            .count(),
        1
    );
    assert_eq!(counts(&v)["with_findings"], 1);
}

#[test]
fn old_code_without_the_program_differs_on_every_input() {
    let r = Repo::new("missing");
    r.write("README", "old\n");
    let base = r.commit("before the program existed");
    r.write("prog.sh", PROGRAM);
    r.write("behavior.toml", CONFIG);
    r.commit("add program");
    let (code, v, _) = r.compare(&base);
    // The harness runs on the old code and fails with 127: that is behavior
    // too (the program did not exist), so every input differs.
    assert_eq!(code, 1);
    assert_eq!(counts(&v)["with_findings"], ns(&v).len());
}

#[test]
fn an_outside_config_and_claims_compare_a_repo_without_writing_to_it() {
    let (r, base) = base_repo("outside");
    // Remove the in-code setup, so only the outside one can drive it.
    fs::remove_file(r.dir.join("behavior.toml")).unwrap();
    r.write("prog.sh", &PROGRAM.replace("-gt 500", "-gt 600"));
    let head = r.commit("move the threshold, no config in the code");
    let outside = r.dir.with_extension("setup");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("big.jsonl"), "{\"n\": 550}\n{\"n\": 999}\n").unwrap();
    // A category limited to one source: only "big" inputs may change label.
    let config =
        format!("{CONFIG}[[inputs]]\nkind = \"file\"\nname = \"big\"\npath = \"big.jsonl\"\n")
            .replace(
                "paths = [\"stdout.label\"]",
                "paths = [\"stdout.label\"]\nsources = [\"big\"]",
            );
    fs::write(outside.join("behavior.toml"), config).unwrap();
    fs::write(
        outside.join("claims.toml"),
        "version = 0\n[[claim]]\nid = \"t\"\nsays = \"x\"\n[claim.compare]\ndeclared = [\"label\"]\n",
    )
    .unwrap();
    let out = r.dir.with_extension("out");
    let run = Command::new(BIN)
        .args(["compare", "--base", &base, "--out"])
        .arg(&out)
        .arg("--config")
        .arg(outside.join("behavior.toml"))
        .arg("--claims")
        .arg(outside.join("claims.toml"))
        .current_dir(&r.dir)
        .output()
        .unwrap();
    let v: Value =
        serde_json::from_str(&fs::read_to_string(out.join("comparison.json")).unwrap()).unwrap();
    let results = v["results"].as_array().unwrap();
    let judged = |source: &str| -> Vec<String> {
        results
            .iter()
            .filter(|x| x["source"] == source)
            .flat_map(|x| x["differences"].as_array().unwrap().iter())
            .map(|d| d["judged"].as_str().unwrap().to_string())
            .collect()
    };
    // 550 moved and came from "big": declared. Generated ones that moved
    // are outside the category's source: findings.
    assert_eq!(judged("big"), ["declared"]);
    let generated = judged("numbers");
    assert!(!generated.is_empty() && generated.iter().all(|j| j == "undeclared"));
    assert_eq!(run.status.code(), Some(1));
    // Claims from outside the code cannot match the repo: no records.
    assert!(!out.join("evidence").exists());
    assert_eq!(v["config_outside_code"], true);
    // Nothing was written to the repo.
    assert_eq!(r.git(&["status", "--porcelain"]), "");
    assert_eq!(r.git(&["rev-parse", "HEAD"]), head);
    fs::remove_dir_all(&outside).ok();
}
