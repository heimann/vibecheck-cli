//! The library recomputes a comparison from its logs alone, matching what the
//! binary reported, and rejects logs that were edited. Also: the library
//! (everything in src/ outside bin/) names no OS API, so evidence readers can
//! depend on it.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vibecheck_behavior::judge::recompute;

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck-behavior");

// Prints the label, and on n = 7 also the time, so one input is noisy.
const PROGRAM: &str = "#!/bin/sh\nn=$(sed 's/.*\"n\":\\([0-9]*\\).*/\\1/' \"$1\")\nlabel=small\n[ \"$n\" -gt 500 ] && label=big\nat=x\n[ \"$n\" -eq 7 ] && at=$(date +%s%N)\nprintf '{\"label\":\"%s\",\"at\":\"%s\"}\\n' \"$label\" \"$at\"\n";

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
[[inputs]]
kind = "file"
name = "seven"
path = "seven.jsonl"
[[category]]
name = "label"
paths = ["stdout.label"]
sources = ["numbers"]
[[normalize]]
path = "files"
action = "ignore"
reason = "the harness writes no files"
"#;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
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

/// Runs a comparison where the threshold moves, and returns its output dir.
fn run_comparison() -> (std::path::PathBuf, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("vb-rc-{}", std::process::id()));
    let out = dir.with_extension("out");
    fs::remove_dir_all(&dir).ok();
    fs::create_dir_all(&dir).unwrap();
    git(&dir, &["init", "-q", "-b", "main"]);
    git(&dir, &["config", "user.email", "t@example.com"]);
    git(&dir, &["config", "user.name", "t"]);
    fs::write(dir.join("prog.sh"), PROGRAM).unwrap();
    Command::new("chmod")
        .arg("+x")
        .arg(dir.join("prog.sh"))
        .status()
        .unwrap();
    fs::write(dir.join("behavior.toml"), CONFIG).unwrap();
    fs::write(dir.join("seven.jsonl"), "{\"n\": 7}\n").unwrap();
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "base"]);
    let base = git(&dir, &["rev-parse", "HEAD"]);
    fs::write(dir.join("prog.sh"), PROGRAM.replace("-gt 500", "-gt 600")).unwrap();
    git(&dir, &["commit", "-q", "-am", "move the threshold"]);
    let run = Command::new(BIN)
        .args(["compare", "--base", &base, "--out"])
        .arg(&out)
        .current_dir(&dir)
        .output()
        .unwrap();
    assert_eq!(
        run.status.code(),
        Some(1),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );

    (dir, out)
}

#[test]
fn counts_and_differences_recompute_from_the_logs_alone() {
    let (dir, out) = run_comparison();
    let comparison: Value =
        serde_json::from_str(&fs::read_to_string(out.join("comparison.json")).unwrap()).unwrap();
    let observations = fs::read_to_string(out.join("observations.jsonl")).unwrap();
    let r = recompute(&comparison, &observations).unwrap();
    let c = &comparison["counts"];
    assert_eq!(r.inputs, c["inputs"].as_u64().unwrap() as usize);
    assert_eq!(
        r.fully_compared,
        c["fully_compared"].as_u64().unwrap() as usize
    );
    assert_eq!(r.noisy, 1, "the n = 7 input prints the time");
    assert_eq!(r.noisy, c["noisy"].as_u64().unwrap() as usize);
    assert_eq!(r.not_compared, 0);
    assert_eq!(
        r.with_differences,
        c["with_findings"].as_u64().unwrap() as usize
    );
    assert_eq!(
        r.differences.len(),
        c["undeclared_differences"].as_u64().unwrap() as usize
    );
    // Worked out from the inputs, not from the tool: n in 501..=600 moved.
    let moved = comparison["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| {
            let n = serde_json::from_str::<Value>(x["input"].as_str().unwrap()).unwrap()["n"]
                .as_i64()
                .unwrap();
            (501..=600).contains(&n)
        })
        .count();
    assert!(moved > 0);
    assert_eq!(r.differences.len(), moved);
    assert!(r
        .differences
        .iter()
        .all(|d| d.category == "label" && d.path == "stdout.label"));

    edited_logs_are_caught(&comparison, &observations, &r);
    fs::remove_dir_all(&dir).ok();
    fs::remove_dir_all(&out).ok();
}

fn edited_logs_are_caught(
    comparison: &Value,
    observations: &str,
    r: &vibecheck_behavior::judge::Recomputed,
) {
    // An edited log no longer gives the same answer, or is refused.
    let flipped = observations.replacen("\"label\":\"big\"", "\"label\":\"small\"", 1);
    assert_ne!(flipped, observations);
    assert_ne!(recompute(comparison, &flipped).unwrap(), *r);
    let first = observations.lines().next().unwrap();
    let doubled = format!("{first}\n{observations}");
    assert!(recompute(comparison, &doubled)
        .unwrap_err()
        .contains("twice"));
    let dropped: String = observations
        .lines()
        .skip(1)
        .map(|l| format!("{l}\n"))
        .collect();
    assert!(recompute(comparison, &dropped)
        .unwrap_err()
        .contains("missing a run"));
    let extra = observations.replacen("\"source\":", "\"extra\":1,\"source\":", 1);
    assert!(
        recompute(comparison, &extra).is_err(),
        "unknown fields are errors"
    );
    // A noise rule added after the fact changes the answer: readers must
    // take the rules from the record's own comparison.json.
    let mut hiding = comparison.clone();
    hiding["normalizers"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!({
            "path": "stdout.label", "action": "ignore", "reason": "hide it"
        }));
    assert!(recompute(&hiding, observations)
        .unwrap()
        .differences
        .is_empty());
}

/// Std modules that reach the OS.
const OS_MODULES: &[&str] = &["fs", "process", "net", "os", "env", "io", "thread", "time"];
const FORBIDDEN: &[&str] = &[
    "unsafe",
    "extern \"",
    "extern crate",
    "libc",
    "::std::",
    "use std as",
    "#[link",
    "asm!",
];

#[test]
fn the_library_names_no_os_api() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files: Vec<_> = fs::read_dir(&src)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .collect();
    assert!(files.len() >= 8, "library sources missing: {files:?}");
    let mut problems = Vec::new();
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        // Only shipped code: tests at the bottom of a file may do anything.
        let code = text
            .split("#[cfg(test)]")
            .next()
            .unwrap()
            .replace("#![forbid(unsafe_code)]", "");
        for m in OS_MODULES {
            let pat = format!("std::{m}");
            if code.contains(&pat) {
                problems.push(format!("{}: names {pat}", file.display()));
            }
        }
        if code.contains("use std::{") {
            problems.push(format!(
                "{}: grouped std import; name std modules one per line",
                file.display()
            ));
        }
        for token in FORBIDDEN {
            if code.contains(token) {
                problems.push(format!("{}: contains `{token}`", file.display()));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "OS access in vibecheck-behavior's library:\n{}",
        problems.join("\n")
    );
}
