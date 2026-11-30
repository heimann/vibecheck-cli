//! Writes a `vibecheck.toml` from the translated CI jobs. Every setup step
//! and check carries a comment naming the CI job and step it mirrors, and
//! the result is parsed with the core's own reader before it is offered.

use crate::limits::{DEFAULT_CHECK_SECS, DEFAULT_SETUP_SECS};
use crate::translate::{Fate, JobPlan, Role, Translated};
use vibecheck_core::limits::{MAX_CHECKS, MAX_ID_BYTES, MAX_RUN_SECS, MAX_SETUP_STEPS};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendered {
    pub toml: String,
    pub setup: usize,
    pub checks: usize,
    /// CI steps left out because the config was full, in plain words.
    pub dropped: Vec<String>,
    /// Version checks of one tool that ask for different versions, so no
    /// machine passes them all, in plain words.
    pub conflicts: Vec<String>,
}

struct Entry {
    t: Translated,
    sources: Vec<String>,
    id: String,
}

fn toml_str(s: &str) -> String {
    toml::Value::String(s.to_string()).to_string()
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut out = out.trim_end_matches('-').to_string();
    out.truncate(MAX_ID_BYTES - 4);
    let out = out.trim_end_matches('-').to_string();
    if out.is_empty() || out.starts_with("setup-") {
        format!("ci-{out}").trim_end_matches('-').to_string()
    } else {
        out
    }
}

/// A check's name: the step's own name when CI gave it one, else its
/// command (`./test.sh` -> `test`, `cargo fmt --all` -> `cargo-fmt`), never
/// the CI job's name glued on.
fn check_id(label: &str, command: &str) -> String {
    let auto = label
        .strip_prefix("Run ")
        .is_some_and(|rest| command.contains(rest.trim()));
    if !auto {
        return slug(label);
    }
    // The last command of an `a && b` chain is the one that checks.
    let last = command.rsplit("&&").next().unwrap_or(command);
    let words: Vec<String> = last
        .split_whitespace()
        .take_while(|w| !w.starts_with('-') && !w.contains('='))
        .take(3)
        .map(|w| {
            let file = w.rsplit('/').next().unwrap_or(w);
            if w.contains('/') {
                file.split('.').next().unwrap_or(file).to_string()
            } else {
                file.to_string()
            }
        })
        .collect();
    slug(&words.join(" "))
}

fn unique(id: String, taken: &[String]) -> String {
    if !taken.contains(&id) {
        return id;
    }
    let mut n = 2;
    loop {
        let c = format!("{id}-{n}");
        if !taken.contains(&c) {
            return c;
        }
        n += 1;
    }
}

/// Files whose comments start with `#`, where a license header goes as
/// `#` lines: by extension, or by name.
pub const HASH_COMMENT_EXTS: &[&str] = &["toml", "yml", "yaml", "sh", "py", "rb", "pl"];
pub const HASH_COMMENT_NAMES: &[&str] = &["Makefile", "Dockerfile", "Gemfile", "Rakefile"];

/// The license header this repo's own `#`-comment files share, to put on
/// the files adopt writes, so a check that wants one on every file passes
/// them: the leading `#` block (after any `#!` line) that names a copyright
/// or an SPDX license, the most common one with years set aside, and only
/// when at least two files carry it. `files` are (name, text).
pub fn license_header(files: &[(String, String)]) -> Option<String> {
    // (block with digits blanked, the block as one file has it, files)
    let mut groups: Vec<(String, String, usize)> = Vec::new();
    for (_, text) in files {
        let mut lines = text.lines().peekable();
        if lines.peek().is_some_and(|l| l.starts_with("#!")) {
            lines.next();
        }
        let block: Vec<&str> = lines.take_while(|l| l.starts_with('#')).collect();
        let joined = block.join("\n");
        let lower = joined.to_ascii_lowercase();
        let names_license =
            lower.contains("copyright") || lower.contains("spdx-license-identifier");
        if block.is_empty() || block.len() > 40 || !names_license {
            continue;
        }
        let norm: String = joined
            .chars()
            .map(|c| if c.is_ascii_digit() { '0' } else { c })
            .collect();
        match groups.iter_mut().find(|g| g.0 == norm) {
            Some(g) => g.2 += 1,
            None => groups.push((norm, joined, 1)),
        }
    }
    let mut best: Option<(String, String, usize)> = None;
    for g in groups {
        if best.as_ref().is_none_or(|b| g.2 > b.2) {
            best = Some(g);
        }
    }
    best.filter(|b| b.2 >= 2).map(|b| format!("{}\n", b.1))
}

/// A header line that remembers `--matrix`, so later runs pick the same combination.
pub const MATRIX_LINE: &str = "# vibecheck adopt --matrix ";

/// The config for every merge-check job's translated steps.
pub fn render(plans: &[JobPlan], matrix: &[(String, String)]) -> Result<Rendered, String> {
    let mut setup: Vec<Entry> = Vec::new();
    let mut checks: Vec<Entry> = Vec::new();
    let mut dropped = Vec::new();
    for p in plans.iter().filter(|p| p.role == Role::MergeCheck) {
        let wf = p.workflow.rsplit('/').next().unwrap_or(&p.workflow);
        for s in &p.steps {
            let source = format!("{wf} / {} / {}", p.display, s.display);
            let (list, t, limit) = match &s.fate {
                Fate::Setup(t) => (&mut setup, t, MAX_SETUP_STEPS),
                Fate::Check(t) => (&mut checks, t, MAX_CHECKS),
                _ => continue,
            };
            if let Some(e) = list.iter_mut().find(|e| e.t.command == t.command) {
                e.sources.push(source);
                continue;
            }
            if list.len() == limit {
                dropped.push(format!(
                    "{source}: vibecheck.toml holds at most {limit} of these"
                ));
                continue;
            }
            let taken: Vec<String> = list.iter().map(|e| e.id.clone()).collect();
            let base = if t.kind == "environment" {
                let tool = t
                    .command
                    .trim_start_matches("v=$(")
                    .split(' ')
                    .next()
                    .unwrap_or("tool");
                slug(&format!("{tool}-version"))
            } else {
                check_id(s.display.rsplit(" / ").next().unwrap_or(""), &t.command)
            };
            list.push(Entry {
                t: t.clone(),
                sources: vec![source],
                id: unique(base, &taken),
            });
        }
    }
    let conflicts = version_conflicts(&checks);
    fit_timeouts(&mut setup, &mut checks);
    let mut toml = text(&setup, &checks);
    for (k, v) in matrix {
        toml = toml.replacen(
            "parallel = 1\n",
            &format!("parallel = 1\n{MATRIX_LINE}{k}={v}\n"),
            1,
        );
    }
    if !checks.is_empty() {
        vibecheck_core::config::parse(toml.as_bytes())
            .map_err(|e| format!("the vibecheck.toml written from CI does not parse: {e}"))?;
    }
    Ok(Rendered {
        toml,
        setup: setup.len(),
        checks: checks.len(),
        dropped,
        conflicts,
    })
}

/// The tool and version a version check asks for, from the line it prints
/// when the machine differs: `CI uses <tool> <version>`.
fn wanted(t: &Translated) -> Option<(&str, &str)> {
    let rest = t.command.split("CI uses ").nth(1)?;
    let rest = rest.split('"').next()?;
    rest.split_once(' ')
}

/// Required version checks of the same tool that want different versions:
/// two jobs whose matrices picked different combinations.
fn version_conflicts(checks: &[Entry]) -> Vec<String> {
    let versions: Vec<(&str, &str, &Entry)> = checks
        .iter()
        .filter(|e| e.t.kind == "environment")
        .filter_map(|e| wanted(&e.t).map(|(tool, v)| (tool, v, e)))
        .collect();
    let mut out = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    for (tool, _, _) in &versions {
        if seen.contains(tool) {
            continue;
        }
        seen.push(tool);
        let of_tool: Vec<&(&str, &str, &Entry)> =
            versions.iter().filter(|(t, _, _)| t == tool).collect();
        let mut wants: Vec<&str> = of_tool.iter().map(|(_, v, _)| *v).collect();
        wants.sort_unstable();
        wants.dedup();
        if wants.len() < 2 {
            continue;
        }
        let each: Vec<String> = of_tool
            .iter()
            .map(|(_, v, e)| format!("{tool} {v} (check {})", e.id))
            .collect();
        out.push(format!(
            "WARNING: vibecheck.toml asks for {}, and no machine has both, so a run always fails. \
             Delete vibecheck.toml and rerun adopt with --matrix to pick one combination for every job",
            each.join(" and ")
        ));
    }
    out
}

/// CI's timeouts where it gave them, otherwise the defaults, scaled down
/// together when they add up to more than a run may take.
fn fit_timeouts(setup: &mut [Entry], checks: &mut [Entry]) {
    let total = |s: &[Entry], c: &[Entry]| -> u64 {
        s.iter()
            .map(|e| e.t.timeout_secs.unwrap_or(DEFAULT_SETUP_SECS))
            .sum::<u64>()
            + c.iter()
                .map(|e| e.t.timeout_secs.unwrap_or(DEFAULT_CHECK_SECS))
                .sum::<u64>()
    };
    let sum = total(setup, checks);
    if sum <= MAX_RUN_SECS {
        return;
    }
    for (e, default) in setup
        .iter_mut()
        .map(|e| (e, DEFAULT_SETUP_SECS))
        .chain(checks.iter_mut().map(|e| (e, DEFAULT_CHECK_SECS)))
    {
        let t = e.t.timeout_secs.unwrap_or(default);
        e.t.timeout_secs = Some((t * MAX_RUN_SECS / sum).max(30));
    }
}

fn cache_dirs(all: &[&Entry]) -> Vec<&'static str> {
    let has = |w: &str| all.iter().any(|e| e.t.command.contains(w));
    let mut dirs = Vec::new();
    if has("cargo ") {
        dirs.push("target");
    }
    if has("mix ") {
        dirs.extend(["deps", "_build"]);
    }
    dirs
}

fn text(setup: &[Entry], checks: &[Entry]) -> String {
    let all: Vec<&Entry> = setup.iter().chain(checks).collect();
    let mut pass = vec!["PATH", "HOME", "LANG"];
    if all.iter().any(|e| e.t.command.contains("cargo ")) {
        pass.extend(["CARGO_HOME", "RUSTUP_HOME"]);
    }
    let list = |v: &[&str]| v.iter().map(|s| toml_str(s)).collect::<Vec<_>>().join(", ");
    let mut out = String::from(
        "version = 0\n\
         # Written by `vibecheck adopt` from your CI. Edit freely. Each check names\n\
         # the CI step it copies; adopt matches them by command when it compares.\n\
         # Checks run one at a time; raise `parallel` once they can share a machine.\n\
         parallel = 1\n\n[env]\n",
    );
    out.push_str(&format!("pass = [{}]\n", list(&pass)));
    // As GitHub, GitLab and CircleCI set it; each job's own variables stay
    // in its commands, and verify gives every run its own global git config.
    out.push_str("set = { CI = \"true\" }\n");
    out.push_str(&format!("cache_dirs = [{}]\n", list(&cache_dirs(&all))));
    for e in setup {
        out.push('\n');
        for s in &e.sources {
            out.push_str(&format!("# CI: {s}\n"));
        }
        out.push_str(&format!(
            "[[setup]]\nrun = {}\ntimeout_secs = {}\n",
            toml_str(&e.t.command),
            e.t.timeout_secs.unwrap_or(DEFAULT_SETUP_SECS)
        ));
    }
    for e in checks {
        out.push('\n');
        for s in &e.sources {
            out.push_str(&format!("# CI: {s}\n"));
        }
        out.push_str(&format!(
            "[[check]]\nid = {}\nkind = {}\nrun = {}\nrequired = {}\ntimeout_secs = {}\n",
            toml_str(&e.id),
            toml_str(&e.t.kind),
            toml_str(&e.t.command),
            e.t.required,
            e.t.timeout_secs.unwrap_or(DEFAULT_CHECK_SECS)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_license_header_is_the_one_the_repos_files_share() {
        let f = |n: &str, t: &str| (n.to_string(), t.to_string());
        let mit = "# Copyright (c) 2026 Example Inc.\n#\n# Permission is hereby granted\n";
        let files = [
            f("Taskfile.yml", &format!("{mit}\nversion: 3\n")),
            f(
                "install.sh",
                &format!("#!/bin/sh\n{}\nset -e\n", mit.replace("2026", "2024")),
            ),
            f("other.yml", "# Builds the site\nx: 1\n"),
            f("Dockerfile", "FROM alpine\n"),
        ];
        assert_eq!(license_header(&files).as_deref(), Some(mit));
        // One file alone is not how the repo does it, and a plain comment is no license.
        assert_eq!(license_header(&files[..1]), None);
        assert_eq!(license_header(&[files[2].clone(), files[2].clone()]), None);
    }
    use crate::translate::plan;
    use crate::workflow::read;

    #[test]
    fn writes_a_config_the_core_reads_with_shared_steps_once() {
        let src = "on: push\njobs:\n  lint:\n    steps:\n      - run: npm ci\n      - run: npm run lint\n\
                   \x20 test:\n    steps:\n      - run: npm ci\n      - name: Unit tests\n        run: npm test\n\
                   \x20       timeout-minutes: 5\n  setup-x:\n    steps:\n      - run: cargo test\n";
        let w = read("ci.yml", src).unwrap();
        let r = render(&plan(&[w], &|_| None, &[]), &[("node".into(), "22".into())]).unwrap();
        assert!(r.toml.contains("\n# vibecheck adopt --matrix node=22\n"));
        assert_eq!((r.setup, r.checks), (1, 3));
        assert!(r.toml.contains(
            "# CI: ci.yml / lint / Run npm ci\n# CI: ci.yml / test / Run npm ci\n[[setup]]"
        ));
        assert!(r.toml.contains("id = \"unit-tests\""), "{}", r.toml);
        assert!(r.toml.contains("timeout_secs = 300"));
        assert!(r.toml.contains("id = \"cargo-test\""), "{}", r.toml);
        assert!(r.toml.contains("cache_dirs = [\"target\"]"));
        assert!(r.toml.contains("\"CARGO_HOME\""));
    }
}
