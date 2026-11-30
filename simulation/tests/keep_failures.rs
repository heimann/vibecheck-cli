//! Claim sim-runs-leave-kept-failures-alone: a claim's run never changes
//! the tracked kept-failures file, so a review can tell what caught a break;
//! the failure stays in the log, and `vibecheck-sim keep` adds it from there.

#![allow(clippy::expect_used, clippy::let_underscore_must_use)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const SIM: &str = env!("CARGO_BIN_EXE_vibecheck-sim");

/// A runner that reports one property with one failing case.
const FAILING_RUNNER: &str = r#"
r="$VIBECHECK_SIM_REPORT"
printf '%s\n' '{"t":"start","property":"p","runner":"fake","seed":"7","cases":1}' >> "$r"
printf '%s\n' '{"t":"failure","property":"p","seed":"7","case":1,"input":"3","shrinks":0,"replay":{"tape":[3]},"message":"three is wrong"}' >> "$r"
printf '%s\n' '{"t":"end","property":"p","passed":0,"discarded":0,"failed":1,"labels":{},"digest":"0000000000000000000000000000000000000000000000000000000000000000","checkpoints":{"1":"0000000000000000000000000000000000000000000000000000000000000000"}}' >> "$r"
exit 1
"#;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vibecheck-sim-keep-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).expect("temp dir");
    d
}

fn run(d: &Path, keep: Option<&str>) -> Output {
    let mut c = Command::new(SIM);
    c.current_dir(d)
        .env_remove("VIBECHECK_SIM_KEEP")
        .args(["run", "--seed", "1", "--cases", "100"])
        .args(["--regressions", "kept.sim-regressions.jsonl"])
        .args(["--", "sh", "-c", FAILING_RUNNER]);
    if let Some(v) = keep {
        c.env("VIBECHECK_SIM_KEEP", v);
    }
    c.output().expect("vibecheck-sim runs")
}

/// One failure kept before the run, for property `p` with tape [1].
fn kept() -> String {
    let id = vibecheck_sim::regressions::id_of("p", &serde_json::json!({"tape": [1]}));
    format!("{{\"property\":\"p\",\"id\":\"{id}\",\"replay\":{{\"tape\":[1]}},\"input\":\"1\",\"message\":\"m\",\"seed\":\"7\"}}\n")
}

fn kept_ids(d: &Path) -> Vec<String> {
    kept_ids_of(&std::fs::read_to_string(d.join("kept.sim-regressions.jsonl")).expect("kept file"))
}

fn kept_ids_of(text: &str) -> Vec<String> {
    text.lines()
        .map(|l| {
            let v: serde_json::Value = serde_json::from_str(l).expect("json line");
            v["id"].as_str().unwrap_or_default().to_string()
        })
        .collect()
}

#[test]
fn a_failing_run_leaves_the_kept_file_alone_and_keep_adds_it_from_the_log() {
    let d = dir("default");
    std::fs::write(d.join("kept.sim-regressions.jsonl"), kept()).expect("write");
    let out = run(&d, None);
    let log = String::from_utf8_lossy(&out.stdout).to_string();
    assert_eq!(
        out.status.code(),
        Some(1),
        "the failing case fails the run:\n{log}"
    );
    assert!(
        std::fs::read_to_string(d.join("kept.sim-regressions.jsonl")).expect("read") == kept(),
        "a run changed the kept-failures file:\n{log}"
    );
    assert!(
        log.contains("vibecheck-sim keep"),
        "the run says how to keep it:\n{log}"
    );

    std::fs::write(d.join("run.log"), &log).expect("write log");
    let k = Command::new(SIM)
        .current_dir(&d)
        .args(["keep", "run.log", "kept.sim-regressions.jsonl"])
        .output()
        .expect("keep runs");
    assert!(k.status.success(), "{}", String::from_utf8_lossy(&k.stderr));
    let ids = kept_ids(&d);
    assert_eq!(
        ids.len(),
        2,
        "keep adds the one new failure after the old one: {ids:?}"
    );
    assert_eq!(ids[0], kept_ids_of(&kept())[0]);

    // Keeping the same log again adds nothing.
    let again = Command::new(SIM)
        .current_dir(&d)
        .args(["keep", "run.log", "kept.sim-regressions.jsonl"])
        .output()
        .expect("keep runs");
    assert!(again.status.success());
    assert_eq!(kept_ids(&d), ids);
}

#[test]
fn asking_with_vibecheck_sim_keep_writes_the_kept_file() {
    let d = dir("asked");
    std::fs::write(d.join("kept.sim-regressions.jsonl"), kept()).expect("write");
    let out = run(&d, Some("1"));
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        kept_ids(&d).len(),
        2,
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
