//! The core must not reach the OS except through the four traits (spec:
//! "enforce it with a lint, not by convention"). Clippy's disallowed lists in
//! crates/vibecheck-core/clippy.toml catch known std paths; this test catches
//! what a list of paths cannot: `use std::{fs, ..}` aliases, std modules the
//! list forgot, FFI and `unsafe`, and a new dependency that could do I/O on
//! the core's behalf. A failure here means: route the effect through a trait,
//! or, for a dependency, review it and add it below and to docs/dependencies.md.

#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// Std modules that touch the OS. `std::sync`, `std::collections` and the like are fine.
const OS_MODULES: &[&str] = &["fs", "process", "net", "os", "env", "io", "thread", "time"];

/// Tokens that are never allowed in shipped core code.
const FORBIDDEN: &[&str] = &[
    "unsafe",
    "extern \"",
    "extern crate",
    "libc",
    "::std::",
    "use std as",
    "use core as",
    "#[link",
    "asm!",
];

/// Every crate the core may pull in (from Cargo.lock), each reviewed for doing
/// no I/O at run time. Proc-macro crates (serde_derive, syn, ...) run only in
/// the compiler. `libc` is here because `cpufeatures` uses it to detect CPU
/// features on some targets; the core itself may not name it (see FORBIDDEN).
const ALLOWED_DEPS: &[&str] = &[
    "base64",
    "block-buffer",
    "cfg-if",
    "const-oid",
    "convert_case",
    "cpufeatures",
    "crypto-common",
    "curve25519-dalek",
    "curve25519-dalek-derive",
    "digest",
    "ed25519",
    "ed25519-dalek",
    "equivalent",
    "fiat-crypto",
    "hashbrown",
    "hybrid-array",
    "indexmap",
    "itoa",
    "libc",
    "memchr",
    "proc-macro2",
    "quote",
    "rustc_version",
    "semver",
    "serde",
    "serde_core",
    "serde_derive",
    "serde_json",
    "serde_spanned",
    "sha2",
    "signature",
    "subtle",
    "syn",
    "synstructure",
    "toml",
    "toml_datetime",
    "toml_parser",
    "toml_writer",
    "typenum",
    "unicode-ident",
    "verus_builtin",
    "verus_builtin_macros",
    "verus_prettyplease",
    "verus_state_machines_macros",
    "verus_syn",
    "vibecheck-core",
    "vibecheck-result",
    // The simulation evidence crate. Only a dev-dependency of the core today
    // (it runs the simulator as a property); its pure library part is held to
    // the same rule by `simulation_library_names_no_os_api` below.
    "vibecheck-sim",
    "vstd",
    "winnow",
    "zeroize",
    "zmij",
];

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Rust files of a crate's `src`, without the test-only simulator.
fn shipped_sources(src: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![src.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() && path.file_name().unwrap() != "sim" {
                dirs.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// The code before the file's `#[cfg(test)]` part, with `//` comments removed.
fn shipped_code(text: &str) -> String {
    let mut code = String::new();
    for line in text.lines() {
        if line.trim_start().starts_with("#[cfg(test)]") {
            break;
        }
        let line = line.split("//").next().unwrap_or("");
        code.push_str(line);
        code.push('\n');
    }
    code
}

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

fn check_crate(src: &Path) -> Vec<String> {
    let mut problems = Vec::new();
    for file in shipped_sources(src) {
        let text = std::fs::read_to_string(&file).unwrap();
        // Forbidding unsafe code is the one allowed mention of it.
        let code = shipped_code(&text).replace("#![forbid(unsafe_code)]", "");
        let name = file
            .strip_prefix(workspace())
            .unwrap_or(&file)
            .display()
            .to_string();
        for module in std_modules(&code) {
            if OS_MODULES.contains(&module.as_str()) {
                problems.push(format!("{name}: uses std::{module}"));
            }
        }
        for token in FORBIDDEN {
            if code.contains(token) {
                problems.push(format!("{name}: contains `{token}`"));
            }
        }
    }
    problems
}

#[test]
fn core_and_result_crates_name_no_os_api() {
    let mut problems = Vec::new();
    // The reviewer and `vibecheck adopt` live outside crates/ but obey the same rule.
    for src in [
        workspace().join("crates/vibecheck-core/src"),
        workspace().join("crates/vibecheck-result/src"),
        workspace().join("reviewer/src"),
        workspace().join("adopt/src"),
    ] {
        assert!(
            !shipped_sources(&src).is_empty(),
            "no sources in {}",
            src.display()
        );
        problems.extend(check_crate(&src));
    }
    assert!(
        problems.is_empty(),
        "OS access outside the shell:\n{}",
        problems.join("\n")
    );
}

#[test]
fn the_scanner_flags_what_it_should() {
    let bad = "use std::{\n  collections::BTreeMap,\n  fs as f,\n};\nfn a() { let _ = std :: process::id(); }";
    let found = std_modules(bad);
    assert!(
        found.contains("fs") && found.contains("process"),
        "{found:?}"
    );
    assert!(
        !std_modules("use crate::time::x; use std::sync::Arc; f(a, fs, env)")
            .iter()
            .any(|m| OS_MODULES.contains(&m.as_str()))
    );
    let code =
        shipped_code("fn a() {}\n// std::fs in a comment\n#[cfg(test)]\nmod t { use std::fs; }");
    assert!(std_modules(&code).is_empty());
}

/// Packages reachable from vibecheck-core in Cargo.lock, without a TOML parser.
fn core_dependency_closure() -> BTreeSet<String> {
    let lock = std::fs::read_to_string(workspace().join("Cargo.lock")).unwrap();
    let mut deps: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for block in lock.split("[[package]]").skip(1) {
        let name = block
            .lines()
            .find_map(|l| l.strip_prefix("name = \""))
            .map(|n| n.trim_end_matches('"').to_string())
            .unwrap();
        let list = block
            .split("dependencies = [")
            .nth(1)
            .map(|d| d.split(']').next().unwrap_or(""))
            .unwrap_or("");
        let names = list
            .split('"')
            .skip(1)
            .step_by(2)
            .map(|d| d.split(' ').next().unwrap().to_string())
            .collect();
        deps.insert(name, names);
    }
    let mut seen = BTreeSet::new();
    let mut stack = vec!["vibecheck-core".to_string()];
    while let Some(name) = stack.pop() {
        if seen.insert(name.clone()) {
            stack.extend(deps.get(&name).cloned().unwrap_or_default());
        }
    }
    seen
}

#[test]
fn core_dependencies_are_the_reviewed_ones() {
    let closure = core_dependency_closure();
    let allowed: BTreeSet<String> = ALLOWED_DEPS.iter().map(|s| s.to_string()).collect();
    let new: Vec<_> = closure.difference(&allowed).collect();
    assert!(new.is_empty(), "unreviewed crates reach the core: {new:?}");
    let gone: Vec<_> = allowed.difference(&closure).collect();
    assert!(
        gone.is_empty(),
        "remove from ALLOWED_DEPS, no longer used: {gone:?}"
    );
}

/// `vibecheck-sim`'s library is read by evidence validators, so it must stay
/// pure too. Only `host.rs` (behind the `host` feature) and the driver binary
/// in `bin/` may touch the OS.
#[test]
fn simulation_library_names_no_os_api() {
    let src = workspace().join("simulation").join("src");
    let files: Vec<PathBuf> = std::fs::read_dir(&src)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .filter(|p| p.file_name().unwrap() != "host.rs")
        .collect();
    assert!(files.len() >= 6, "simulation sources missing: {files:?}");
    let mut problems = Vec::new();
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let code = shipped_code(&text).replace("#![forbid(unsafe_code)]", "");
        for module in std_modules(&code) {
            if OS_MODULES.contains(&module.as_str()) {
                problems.push(format!("{}: uses std::{module}", file.display()));
            }
        }
        for token in FORBIDDEN {
            if code.contains(token) {
                problems.push(format!("{}: contains `{token}`", file.display()));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "OS access in vibecheck-sim's library:\n{}",
        problems.join("\n")
    );
}
