//! `vibecheck-sim`: runs a property suite in any language and judges it, so
//! its log can back a `simulation` claim. See `simulation/README.md`.

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use vibecheck_sim::host::{ENV_CASES, ENV_REGRESSIONS, ENV_REPORT, ENV_SEED};
use vibecheck_sim::judge::{self, Cover, Requirements, INPUTS_PREFIX, RERUN_PREFIX};
use vibecheck_sim::regressions::{self, Entry};
use vibecheck_sim::report::{self, Report, LOG_PREFIX};

const USAGE: &str = "usage:
  vibecheck-sim run [--seed N] [--cases N] [--min-cases N] [--max-discard PCT]
                    [--cover LABEL>=N | LABEL>=N%]... [--expect PROPERTY]...
                    [--regressions FILE]... [--save FILE] -- COMMAND [ARGS]...
  vibecheck-sim summarize LOG
  vibecheck-sim keep LOG FILE
  vibecheck-sim audit [--base REF] FILE...";

/// Cases the same-seed rerun asks for at most.
const RERUN_CASES: u64 = 100;

/// Set to 1 to let `run` add new failures to the first `--regressions` file.
/// Off by default: a claim's run must not change tracked files, or a review
/// cannot tell what caught a break.
const ENV_KEEP: &str = "VIBECHECK_SIM_KEEP";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("run") => run(&args[1..]),
        Some("summarize") => summarize(&args[1..]),
        Some("audit") => audit(&args[1..]),
        Some("keep") => keep(&args[1..]),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("vibecheck-sim: {e}");
            ExitCode::from(2)
        }
    }
}

struct RunArgs {
    seed: Option<u64>,
    cases: u64,
    req: Requirements,
    regressions: Vec<PathBuf>,
    save: Option<PathBuf>,
    command: Vec<String>,
}

fn number(flag: &str, v: Option<&String>) -> Result<u64, String> {
    v.ok_or_else(|| format!("{flag} needs a value"))?
        .parse()
        .map_err(|_| format!("{flag} needs a number"))
}

fn parse_run(args: &[String]) -> Result<RunArgs, String> {
    let mut a = RunArgs {
        seed: None,
        cases: 1000,
        req: Requirements {
            base_seed: 0,
            min_cases: 100,
            max_discard_percent: 50,
            cover: Vec::new(),
            expect: Vec::new(),
        },
        regressions: Vec::new(),
        save: None,
        command: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--seed" => a.seed = Some(number(flag, it.next())?),
            "--cases" => a.cases = number(flag, it.next())?,
            "--min-cases" => a.req.min_cases = number(flag, it.next())?,
            "--max-discard" => a.req.max_discard_percent = number(flag, it.next())?,
            "--cover" => a
                .req
                .cover
                .push(Cover::parse(it.next().ok_or("--cover needs a rule")?)?),
            "--expect" => a
                .req
                .expect
                .push(it.next().ok_or("--expect needs a name")?.clone()),
            "--regressions" => a
                .regressions
                .push(it.next().ok_or("--regressions needs a file")?.into()),
            "--save" => a.save = Some(it.next().ok_or("--save needs a file")?.into()),
            "--" => {
                a.command = it.by_ref().cloned().collect();
            }
            other => return Err(format!("unknown argument {other:?}\n{USAGE}")),
        }
    }
    if a.command.is_empty() {
        return Err(format!("no command after --\n{USAGE}"));
    }
    if a.cases < a.req.min_cases {
        return Err(format!(
            "--cases {} is below --min-cases {}",
            a.cases, a.req.min_cases
        ));
    }
    Ok(a)
}

/// The tree being tested picks the seed, so every change explores new
/// inputs and anyone with the commit gets the same ones.
fn seed_from_tree() -> u64 {
    let out = Command::new("git")
        .args(["rev-parse", "HEAD^{tree}"])
        .output();
    let hex = match out {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).trim().to_string(),
        _ => return 0,
    };
    u64::from_str_radix(hex.get(..15).unwrap_or("0"), 16).unwrap_or(0)
}

fn read_kept(paths: &[PathBuf]) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    for p in paths {
        let text = match std::fs::read_to_string(p) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", p.display())),
        };
        out.extend(regressions::parse(&text).map_err(|e| format!("{}: {e}", p.display()))?);
    }
    Ok(out)
}

/// Runs the suite once; prints its output marked as the runner's, then its
/// report lines with `prefix`. Returns whether it exited 0, and the report.
fn run_suite(a: &RunArgs, seed: u64, cases: u64, prefix: &str) -> Result<(bool, Report), String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let report_path = std::env::temp_dir().join(format!(
        "vibecheck-sim-{}-{stamp}.jsonl",
        std::process::id()
    ));
    let joined: Vec<String> = a.regressions.iter().map(|p| absolute(p)).collect();
    let out = Command::new(&a.command[0])
        .args(&a.command[1..])
        .env(ENV_REPORT, &report_path)
        .env(ENV_SEED, seed.to_string())
        .env(ENV_CASES, cases.to_string())
        .env(ENV_REGRESSIONS, joined.join(":"))
        .output()
        .map_err(|e| format!("could not start {:?}: {e}", a.command[0]))?;
    for line in String::from_utf8_lossy(&out.stdout)
        .lines()
        .chain(String::from_utf8_lossy(&out.stderr).lines())
    {
        println!("  | {line}");
    }
    let text = match std::fs::read_to_string(&report_path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("reading the report: {e}")),
    };
    match std::fs::remove_file(&report_path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(format!("removing the report file: {e}"))
        }
        _ => {}
    }
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        println!("{prefix}{line}");
    }
    let report =
        report::parse(text.lines()).map_err(|e| format!("the runner wrote a bad report: {e}"))?;
    Ok((out.status.success(), report))
}

fn absolute(p: &Path) -> String {
    std::env::current_dir()
        .map(|d| d.join(p))
        .unwrap_or_else(|_| p.to_path_buf())
        .display()
        .to_string()
}

fn run(args: &[String]) -> Result<u8, String> {
    let mut a = parse_run(args)?;
    let seed = a.seed.unwrap_or_else(seed_from_tree);
    a.req.base_seed = seed;
    let kept = read_kept(&a.regressions)?;
    println!(
        "vibecheck-sim: base seed {seed}, {} cases per property, {} kept failures",
        a.cases,
        kept.len()
    );
    let (ok, first) = run_suite(&a, seed, a.cases, LOG_PREFIX)?;
    let failed = first.properties.iter().any(|p| p.end.failed > 0);
    let rerun = if failed {
        None
    } else {
        let cases = rerun_cases(a.cases);
        println!("vibecheck-sim: rerunning {cases} cases with the same seed");
        Some(run_suite(&a, seed, cases, RERUN_PREFIX)?.1)
    };
    let verdict = judge::judge(&first, rerun.as_ref(), &kept, &a.req, ok);
    let runs: Vec<&Report> = std::iter::once(&first).chain(rerun.as_ref()).collect();
    save_new(&a, &runs, &kept)?;
    for p in &verdict.summary.properties {
        println!(
            "vibecheck-sim: {} ({}, seed {}): {} passed, {} discarded",
            p.name, p.runner, p.seed, p.passed, p.discarded
        );
        for (label, n) in &p.labels {
            println!("vibecheck-sim:     {label}: {n}");
        }
    }
    if verdict.holds() {
        println!(
            "vibecheck-sim: holds; {} kept failures replayed",
            verdict.summary.regressions_replayed
        );
        println!("{INPUTS_PREFIX}{}", verdict.summary.inputs());
        Ok(0)
    } else {
        for p in &verdict.problems {
            println!("vibecheck-sim: FAIL {p}");
        }
        Ok(1)
    }
}

fn rerun_cases(cases: u64) -> u64 {
    let mut k = 1;
    while k * 10 <= cases.min(RERUN_CASES) {
        k *= 10;
    }
    k
}

/// Keeps every new failure in `--save`, or in the first `--regressions`
/// file when `VIBECHECK_SIM_KEEP=1`, so it is replayed on every later run.
/// Failures the same-seed rerun found count too: they are the racy ones.
/// Otherwise the log still holds them, for `vibecheck-sim keep`.
fn save_new(a: &RunArgs, runs: &[&Report], kept: &[Entry]) -> Result<(), String> {
    let mut known = kept.to_vec();
    if let Some(save) = &a.save {
        known.extend(read_kept(std::slice::from_ref(save))?);
    }
    let new = new_failures(runs, known);
    if new.is_empty() {
        return Ok(());
    }
    let keep = std::env::var(ENV_KEEP).is_ok_and(|v| v == "1");
    let target = a.save.as_ref().or(a.regressions.first().filter(|_| keep));
    match (target, a.regressions.first()) {
        (Some(path), _) => append(path, &new),
        (None, Some(file)) => {
            println!(
                "vibecheck-sim: {} new failures, not added to {}; to keep them, run \
                 `vibecheck-sim keep LOG {}` with this log, or run again with {ENV_KEEP}=1",
                new.len(),
                file.display(),
                file.display()
            );
            Ok(())
        }
        (None, None) => {
            println!(
                "vibecheck-sim: {} new failures not kept (no --save or --regressions file)",
                new.len()
            );
            Ok(())
        }
    }
}

fn new_failures(runs: &[&Report], mut known: Vec<Entry>) -> Vec<Entry> {
    let mut new = Vec::new();
    for r in runs {
        let found = regressions::new_entries(r, &known);
        known.extend(found.iter().cloned());
        new.extend(found);
    }
    new
}

/// Adds the new failures in a driver log to a kept-failures file.
fn keep(args: &[String]) -> Result<u8, String> {
    let [log, file] = args else {
        return Err(USAGE.into());
    };
    let text = std::fs::read_to_string(log).map_err(|e| format!("{log}: {e}"))?;
    let (first, rerun) = judge::reports_in_log(&text)?;
    let path = PathBuf::from(file);
    let known = read_kept(std::slice::from_ref(&path))?;
    let runs: Vec<&Report> = std::iter::once(&first).chain(rerun.as_ref()).collect();
    let new = new_failures(&runs, known);
    if new.is_empty() {
        println!("vibecheck-sim: {log} has no failure that {file} does not keep already");
        return Ok(0);
    }
    append(&path, &new)?;
    Ok(0)
}

fn append(path: &Path, new: &[Entry]) -> Result<(), String> {
    let mut text = std::fs::read_to_string(path).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for e in new {
        text.push_str(&regressions::render(e));
    }
    write_atomic(path, &text)?;
    println!(
        "vibecheck-sim: kept {} new failures in {}; commit it, and they are replayed on every run from now on",
        new.len(),
        path.display()
    );
    Ok(())
}

fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("jsonl.tmp");
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    {
        use std::io::Write as _;
        let mut f = std::fs::File::create(&tmp).map_err(err)?;
        f.write_all(text.as_bytes()).map_err(err)?;
        f.sync_all().map_err(err)?;
    }
    std::fs::rename(&tmp, path).map_err(err)
}

fn summarize(args: &[String]) -> Result<u8, String> {
    let [log] = args else {
        return Err(USAGE.into());
    };
    let text = std::fs::read_to_string(log).map_err(|e| format!("{log}: {e}"))?;
    let (inputs, summary) = judge::summarize(&text)?;
    let out = serde_json::json!({ "inputs": inputs, "report": summary });
    println!(
        "{}",
        serde_json::to_string(&out).map_err(|e| e.to_string())?
    );
    Ok(0)
}

/// Fails when a kept failure that was at the base is gone at the head.
fn audit(args: &[String]) -> Result<u8, String> {
    let mut base = std::env::var("VIBECHECK_BASE_COMMIT")
        .ok()
        .filter(|b| !b.is_empty());
    let mut files = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--base" {
            base = Some(it.next().ok_or("--base needs a ref")?.clone());
        } else {
            files.push(a.clone());
        }
    }
    let base =
        base.ok_or("no base: pass --base or run under vibecheck verify (VIBECHECK_BASE_COMMIT)")?;
    if files.is_empty() {
        return Err(USAGE.into());
    }
    let mut removed = Vec::new();
    for f in &files {
        let head = regressions::parse(&std::fs::read_to_string(f).unwrap_or_default())
            .map_err(|e| format!("{f}: {e}"))?;
        let Some(old) = at_ref(&base, f)? else {
            println!(
                "vibecheck-sim: {f}: new since {base}, {} kept failures",
                head.len()
            );
            continue;
        };
        let old = regressions::parse(&old).map_err(|e| format!("{f} at {base}: {e}"))?;
        removed.extend(
            regressions::removed(&old, &head)
                .into_iter()
                .map(|r| format!("{f}: {r}")),
        );
        println!(
            "vibecheck-sim: {f}: {} kept failures at {base}, {} now",
            old.len(),
            head.len()
        );
    }
    if removed.is_empty() {
        println!("vibecheck-sim: no kept failure was removed");
        Ok(0)
    } else {
        for r in &removed {
            println!("vibecheck-sim: FAIL kept failure removed: {r}");
        }
        Ok(1)
    }
}

/// The file at a ref, or `None` if it did not exist there.
fn at_ref(base: &str, file: &str) -> Result<Option<String>, String> {
    let prefix = Command::new("git")
        .args(["rev-parse", "--show-prefix"])
        .output()
        .map_err(|e| e.to_string())?;
    let prefix = String::from_utf8_lossy(&prefix.stdout).trim().to_string();
    let spec = format!("{base}:{prefix}{file}");
    let exists = Command::new("git")
        .args(["cat-file", "-e", &spec])
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| e.to_string())?;
    if !exists.success() {
        let commit = Command::new("git")
            .args(["cat-file", "-e", &format!("{base}^{{commit}}")])
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        return if commit.success() {
            Ok(None)
        } else {
            Err(format!("base {base:?} is not a commit here"))
        };
    }
    let out = Command::new("git")
        .args(["show", &spec])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!("git show {spec} failed"));
    }
    String::from_utf8(out.stdout)
        .map(Some)
        .map_err(|_| format!("{spec} is not UTF-8"))
}
