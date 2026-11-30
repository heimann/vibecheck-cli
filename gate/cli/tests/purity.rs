//! The gate's decision and core must not reach the OS except through their
//! traits, the same rule `crates/vibecheck/tests/core_purity.rs` enforces for
//! the vibecheck core. The simulator (`sim/`) is test-only and skipped.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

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

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut dirs = vec![dir.to_path_buf()];
    while let Some(d) = dirs.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() && p.file_name().unwrap() != "sim" {
                dirs.push(p);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
}

// Copied from crates/vibecheck/tests/core_purity.rs.
/// Every `std::X` or `std::{X, ..}` module named in the code, however it is spaced.
fn std_modules(code: &str) -> BTreeSet<String> {
    let mut flat = code.split_whitespace().collect::<Vec<_>>().join(" ");
    for token in ["::", "{", "}", ","] {
        flat = flat
            .replace(&format!(" {token}"), token)
            .replace(&format!("{token} "), token);
    }
    let mut found = BTreeSet::new();
    for (i, _) in flat.match_indices("std::") {
        let word_start = flat[..i]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_'));
        if !word_start {
            continue;
        }
        let rest = &flat[i + 5..];
        // `std::{a, b::c}` names a and b; `std::a::b` names only a.
        let names = match rest.strip_prefix('{') {
            Some(group) => group.split('}').next().unwrap_or(""),
            None => rest
                .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .next()
                .unwrap_or(""),
        };
        for name in names.split(',') {
            let module: String = name
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            found.insert(module);
        }
    }
    found
}

#[test]
fn gate_core_and_decision_name_no_os_api() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    sources(&root.join("core/src"), &mut files);
    sources(&root.join("decide/src"), &mut files);
    assert!(files.len() > 5);
    let mut problems = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        let mut code = String::new();
        for line in text.lines() {
            if line.trim_start().starts_with("#[cfg(test)]") {
                break;
            }
            code.push_str(line.split("//").next().unwrap_or(""));
            code.push('\n');
        }
        let code = code.replace("#![forbid(unsafe_code)]", "");
        for m in std_modules(&code) {
            if OS_MODULES.contains(&m.as_str()) {
                problems.push(format!("{}: names std::{m}", f.display()));
            }
        }
        for t in FORBIDDEN {
            if code.contains(t) {
                problems.push(format!("{}: contains {t}", f.display()));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "OS access outside the gate shell:\n{}",
        problems.join("\n")
    );
}
