//! vibecheck-behavior: run old and new code on the same inputs, and turn every
//! difference no claim declared into a finding. See behavior/README.md.

mod engine;
mod report;
mod run;
mod sign;
mod time;

use vibecheck_behavior::{claims, config, inputs, json, limits};

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage:
  vibecheck-behavior compare --base <ref> [--head <ref>] [--out <dir>] [--session <id>] [--keep-copies]
                             [--config <behavior.toml>] [--claims <claims.toml>]

exit status: 0 nothing undeclared differs and every input was compared fully;
1 an undeclared difference (a finding); 2 usage or config error;
4 could not run; 5 no finding, but some inputs or parts can't tell";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match parse(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("vibecheck-behavior: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match compare(parsed) {
        Ok(code) => ExitCode::from(code),
        Err((code, e)) => {
            eprintln!("vibecheck-behavior: {e}");
            ExitCode::from(code)
        }
    }
}

fn parse(args: &[String]) -> Result<engine::Args, String> {
    let mut it = args.iter();
    if it.next().map(String::as_str) != Some("compare") {
        return Err("the only command is `compare`".into());
    }
    let mut a = engine::Args {
        repo: PathBuf::from("."),
        base: String::new(),
        head: "HEAD".into(),
        out: None,
        keep: false,
        session: std::env::var("VIBECHECK_SESSION").ok(),
        config: None,
        claims: None,
    };
    while let Some(arg) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--base" => a.base = value()?,
            "--head" => a.head = value()?,
            "--out" => a.out = Some(PathBuf::from(value()?)),
            "--session" => a.session = Some(value()?),
            "--keep-copies" => a.keep = true,
            "--config" => a.config = Some(PathBuf::from(value()?)),
            "--claims" => a.claims = Some(PathBuf::from(value()?)),
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    if a.base.is_empty() {
        return Err("--base is required".into());
    }
    Ok(a)
}

fn compare(args: engine::Args) -> Result<u8, (u8, String)> {
    let say = |line: &str| eprintln!("vibecheck-behavior: {line}");
    let plan = engine::plan(args).map_err(|e| (2, e))?;
    let ready = engine::prepare(&plan, &say).map_err(|e| (4, e))?;
    let (old, new) = engine::run_all(&plan, &ready, &say).map_err(|e| (4, e))?;
    let inputs = &ready.gathered.inputs;
    let results = engine::judge_all(&plan, inputs, &old, &new).map_err(|e| (4, e))?;
    let s = report::summarize(&results);
    let (dups, per_source) = (ready.gathered.duplicates, &ready.gathered.per_source);
    let key = sign::signing_key();
    let write = || -> Result<Vec<(String, String)>, String> {
        let obs_sha = report::write_observations(&plan, &results, &old, &new)?;
        let value = report::comparison_value(&plan, &results, &s, dups, per_source);
        let cmp_sha = report::write_text(
            &plan.out.join("comparison.json"),
            &format!("{}\n", json::canonical(&value)?),
        )?;
        report::write_text(
            &plan.out.join("report.md"),
            &report::markdown(&plan, &results, &s, per_source, dups),
        )?;
        report::write_records(
            &plan,
            &results,
            &s,
            &[
                ("comparison.json", cmp_sha),
                ("observations.jsonl", obs_sha),
            ],
            key.as_ref().ok(),
        )
    };
    let records = write().map_err(|e| (4, e))?;
    if !plan.keep {
        std::fs::remove_dir_all(&plan.work).ok();
    }
    say(&format!(
        "{} inputs: {} same, {} only declared differences, {} with findings ({} differences), {} noisy, {} not compared",
        s.total, s.same, s.declared_only, s.findings, s.undeclared, s.noisy, s.not_compared
    ));
    for (id, outcome) in &records {
        say(&format!("evidence for `{id}`: {outcome}"));
    }
    match (&key, records.is_empty()) {
        (Ok(_), false) => say("evidence records signed with this machine's vibecheck key"),
        (Err(e), false) => say(&format!(
            "evidence records left unsigned, so vibecheck evidence add will refuse them: {e}"
        )),
        _ => {}
    }
    say(&format!("report: {}", plan.out.join("report.md").display()));
    Ok(u8::try_from(report::exit_code(&s)).unwrap_or(4))
}
