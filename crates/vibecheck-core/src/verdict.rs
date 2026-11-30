//! Whether a test noticed a deliberate break: the one rule the reviewer uses
//! to label each break and `evidence` uses to recompute that label.
//!
//! A break counts as caught when the claim's test fails with it in place and
//! passed without it: the clean run exited 0, in time, with no failure
//! summary or build error in its log; the broken run exited non-zero by
//! itself, in time, with no signal, no build error, and without changing a
//! tracked file. A run that never finished, was killed by a signal, did not
//! build, or changed tracked code says nothing about the break, so it is
//! never caught (principle 1). The rule reads only the run's exit status and
//! the two logs, so any reader re-derives it from the committed logs.

use crate::evidence::MutantResult;

/// How one run ended, as the record states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ended<'a> {
    /// `None` when a signal ended it.
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub log: &'a str,
}

/// Lines a test runner prints only when at least one test failed.
fn has_failure_summary(log: &str) -> bool {
    log.lines().any(|l| {
        let l = l.trim();
        l.starts_with("test result: FAILED")                  // cargo test
            || counted(l, "# fail ")                         // node --test (TAP)
            || counted(l, "ℹ fail ")                         // node --test (spec reporter)
            || exunit_failures(l)                            // mix test
            || (l.starts_with("Tests:") && l.contains(" failed")) // jest
            || pytest_failed(l)
            || l.starts_with("FAILED (failures=") || l.starts_with("FAILED (errors=") // unittest
            || (l.starts_with("FAIL\t") || l == "FAIL") // go test
    })
}

/// `# fail 2`, with a count above zero.
fn counted(line: &str, prefix: &str) -> bool {
    line.strip_prefix(prefix)
        .and_then(|n| n.trim().parse::<u64>().ok())
        .is_some_and(|n| n > 0)
}

/// ExUnit's summary: `12 tests, 1 failure` or `3 failures`.
fn exunit_failures(line: &str) -> bool {
    let Some((_, tail)) = line
        .split_once(" tests, ")
        .or_else(|| line.split_once(" test, "))
    else {
        return false;
    };
    let mut words = tail.split_whitespace();
    let n = words.next().and_then(|n| n.parse::<u64>().ok());
    let word = words.next().unwrap_or("");
    n.is_some_and(|n| n > 0) && word.trim_end_matches(',').starts_with("failure")
}

/// `==== 2 failed, 10 passed in 0.1s ====`
fn pytest_failed(line: &str) -> bool {
    line.starts_with('=')
        && line.split([',', '=']).any(|part| {
            let mut w = part.split_whitespace();
            let n = w.next().and_then(|n| n.parse::<u64>().ok());
            n.is_some_and(|n| n > 0) && w.next() == Some("failed")
        })
}

/// Signs that the code did not build or load, so no test judged the break.
fn has_build_error(log: &str) -> bool {
    const MARKERS: &[&str] = &[
        "error[E",                  // rustc
        "error: could not compile", // cargo
        "== Compilation error",     // mix
        "(CompileError)",           // elixir
        "(SyntaxError)",            // elixir
        "(TokenMissingError)",      // elixir
        "SyntaxError:",             // node, python
        "ERR_MODULE_NOT_FOUND",     // node
        "error TS",                 // tsc
        "IndentationError:",        // python
        "[build failed]",           // go
        "ERROR collecting",         // pytest
    ];
    MARKERS.iter().any(|m| log.contains(m))
}

/// A run that failed and also printed a test runner's failure summary, so its
/// log says which test failed, not only that the command exited non-zero.
pub fn names_a_failure(log: &str) -> bool {
    has_failure_summary(log)
}

/// Whether a clean run is usable as a baseline: it passed, in time, and its
/// log shows no failure summary or build error.
pub fn clean_run_usable(clean: Ended<'_>) -> bool {
    clean.exit_code == Some(0)
        && !clean.timed_out
        && !has_failure_summary(clean.log)
        && !has_build_error(clean.log)
}

/// The verdict for one run with a break in place, against the same test's
/// clean run. `changed_tracked` is whether the run left a tracked file other
/// than the broken one different from the commit.
pub fn verdict(run: Ended<'_>, changed_tracked: bool, clean: Ended<'_>) -> MutantResult {
    // A hang may be the test noticing, or the break looping; it can't tell.
    if run.timed_out || changed_tracked || !clean_run_usable(clean) {
        return MutantResult::Unclear;
    }
    match run.exit_code {
        Some(0) => MutantResult::Survived,
        // No exit code, or a shell's 128 + signal: something killed it.
        None => MutantResult::Unclear,
        Some(n) if !(1..128).contains(&n) => MutantResult::Unclear,
        Some(_) if has_build_error(run.log) => MutantResult::DidNotBuild,
        Some(_) => MutantResult::Killed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(exit_code: Option<i32>, log: &str) -> Ended<'_> {
        Ended {
            exit_code,
            timed_out: false,
            log,
        }
    }

    const CLEAN: Ended<'static> = Ended {
        exit_code: Some(0),
        timed_out: false,
        log: "ok",
    };

    #[test]
    fn a_test_that_fails_on_the_break_catches_it() {
        let cargo = "test a ... FAILED\n\ntest result: FAILED. 2 passed; 1 failed";
        assert_eq!(
            verdict(ran(Some(101), cargo), false, CLEAN),
            MutantResult::Killed
        );
        assert!(names_a_failure(cargo));
        // A plain shell test: exit 1, no runner summary.
        let shell = "Result: 0/1 passed";
        assert_eq!(
            verdict(ran(Some(1), shell), false, CLEAN),
            MutantResult::Killed
        );
        assert!(!names_a_failure(shell));
        let node = "# tests 4\n# pass 3\n# fail 1\n";
        assert!(names_a_failure(node) && !names_a_failure("# fail 0"));
        assert!(names_a_failure("12 tests, 1 failure") && !names_a_failure("12 tests, 0 failures"));
        assert!(names_a_failure("FAILED (failures=1)"));
        assert!(names_a_failure("===== 1 failed, 3 passed in 0.12s ====="));
    }

    #[test]
    fn hangs_signals_builds_and_changed_files_never_catch() {
        let failed = "test result: FAILED";
        let t = Ended {
            exit_code: None,
            timed_out: true,
            log: failed,
        };
        assert_eq!(verdict(t, false, CLEAN), MutantResult::Unclear);
        assert_eq!(
            verdict(ran(None, failed), false, CLEAN),
            MutantResult::Unclear
        );
        assert_eq!(
            verdict(ran(Some(137), failed), false, CLEAN),
            MutantResult::Unclear
        );
        assert_eq!(
            verdict(ran(Some(-1), failed), false, CLEAN),
            MutantResult::Unclear
        );
        assert_eq!(
            verdict(ran(Some(127), failed), false, CLEAN),
            MutantResult::Killed
        );
        assert_eq!(
            verdict(ran(Some(1), failed), true, CLEAN),
            MutantResult::Unclear
        );
        let rustc = "error[E0308]: mismatched types\nerror: could not compile `x`";
        assert_eq!(
            verdict(ran(Some(101), rustc), false, CLEAN),
            MutantResult::DidNotBuild
        );
        let ex = "== Compilation error in file lib/a.ex ==";
        assert_eq!(
            verdict(ran(Some(1), ex), false, CLEAN),
            MutantResult::DidNotBuild
        );
        assert_eq!(
            verdict(ran(Some(0), failed), false, CLEAN),
            MutantResult::Survived
        );
    }

    #[test]
    fn nothing_counts_against_an_unusable_clean_run() {
        let failed = ran(Some(1), "boom");
        for clean in [
            ran(Some(1), "ok"),
            ran(None, "ok"),
            ran(Some(0), "test result: FAILED. 0 passed"),
            ran(Some(0), "SyntaxError: x"),
            Ended {
                exit_code: Some(0),
                timed_out: true,
                log: "ok",
            },
        ] {
            assert!(!clean_run_usable(clean));
            assert_eq!(verdict(failed, false, clean), MutantResult::Unclear);
            assert_eq!(
                verdict(ran(Some(0), "ok"), false, clean),
                MutantResult::Unclear
            );
        }
    }
}
