//! Reads what Verus itself reported from a `scripts/verus-verify.sh` log:
//! the command line it ran, its summary, its version, and its result for
//! every function it checked. Every reader re-reads these from the stored
//! log, so a record cannot claim more than the checker printed.

use serde_json::Value;

pub const START: &str = "--- verus --output-json ---";
pub const END: &str = "--- end verus --output-json ---";
/// The script prints this before running Verus. Without it the run was not
/// in strict mode, and nothing says the crate had no `assume` in it.
pub const STRICT_COMMAND: &str = "+ cargo verus focus -- --no-cheating --output-json";
pub const MAX_FUNCTIONS: usize = 100_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub strict: bool,
    pub success: bool,
    pub verified: u64,
    pub errors: u64,
    pub version: String,
    pub commit: String,
    /// Every function Verus timed, with whether its proof went through.
    pub functions: Vec<(String, bool)>,
}

pub fn read(log: &str) -> Result<Report, String> {
    let strict = log.lines().any(|l| l.starts_with(STRICT_COMMAND));
    let start = log.find(START).ok_or("the log has no Verus JSON output")?;
    let rest = &log[start + START.len()..];
    let end = rest.find(END).ok_or("the Verus JSON output is cut off")?;
    let json: Value = serde_json::from_str(rest[..end].trim())
        .map_err(|e| format!("Verus printed JSON that does not parse: {e}"))?;
    let results = json
        .get("verification-results")
        .ok_or("Verus printed no verification results")?;
    let flag = |k: &str| results.get(k).and_then(Value::as_bool);
    let count = |k: &str| results.get(k).and_then(Value::as_u64);
    let text = |k: &str| {
        json.get("verus")
            .and_then(|v| v.get(k))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let mut functions = Vec::new();
    let modules = json
        .pointer("/times-ms/smt/smt-run-module-times")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    for m in modules {
        let breakdown = m
            .get("function-breakdown")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for f in breakdown {
            if functions.len() == MAX_FUNCTIONS {
                return Err(format!("Verus listed more than {MAX_FUNCTIONS} functions"));
            }
            let name = f
                .get("function")
                .and_then(Value::as_str)
                .ok_or("a function has no name")?;
            let ok = f
                .get("success")
                .and_then(Value::as_bool)
                .ok_or("a function has no result")?;
            functions.push((name.to_string(), ok));
        }
    }
    Ok(Report {
        strict,
        success: flag("success").ok_or("no success flag")?
            && !flag("encountered-error").unwrap_or(true)
            && !flag("encountered-vir-error").unwrap_or(true),
        verified: count("verified").ok_or("no verified count")?,
        errors: count("errors").ok_or("no error count")?,
        version: text("version"),
        commit: text("commit"),
        functions,
    })
}

impl Report {
    /// Whether Verus checked `name` and its proof went through. A function
    /// Verus skipped (outside `verus!`, `external`) is not listed at all.
    pub fn proved(&self, name: &str) -> bool {
        let mut seen = self.functions.iter().filter(|(n, _)| n == name).peekable();
        seen.peek().is_some() && seen.all(|(_, ok)| *ok)
    }

    pub fn clean(&self) -> bool {
        self.strict && self.success && self.errors == 0 && self.verified > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(strict: bool, success: bool, errors: u64, f_ok: bool) -> String {
        let cmd = if strict {
            STRICT_COMMAND
        } else {
            "+ cargo verus focus"
        };
        format!(
            "{cmd}   (in x)\nverus chatter\n{START}\n{}\n{END}\n",
            serde_json::json!({
                "verification-results": {"success": success, "verified": 3, "errors": errors,
                    "encountered-error": false, "encountered-vir-error": false},
                "verus": {"version": "0.2026.11.22.1ce6a59", "commit": "1ce6a59"},
                "times-ms": {"smt": {"smt-run-module-times": [{"function-breakdown": [
                    {"function": "c::Store::read", "success": f_ok},
                    {"function": "c::other", "success": true}]}]}}
            })
        )
    }

    #[test]
    fn reads_a_clean_run() {
        let r = read(&log(true, true, 0, true)).unwrap();
        assert!(r.clean() && r.proved("c::Store::read") && r.proved("c::other"));
        assert!(
            !r.proved("c::missing"),
            "a function Verus never checked is not proved"
        );
        assert_eq!(r.version, "0.2026.11.22.1ce6a59");
    }

    #[test]
    fn failures_and_lax_runs_are_not_clean() {
        assert!(
            !read(&log(false, true, 0, true)).unwrap().clean(),
            "not strict"
        );
        assert!(!read(&log(true, false, 1, true)).unwrap().clean());
        assert!(!read(&log(true, true, 0, false))
            .unwrap()
            .proved("c::Store::read"));
        assert!(read("no json here").is_err());
        let cut = log(true, true, 0, true).replace(END, "");
        assert!(read(&cut).is_err());
    }
}
