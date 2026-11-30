//! The decision that makes a bundle say "pass".
//!
//! This is the only code whose bug would directly produce a false pass, so it
//! is proved with Verus (`scripts/verus-verify.sh`). `cargo build` compiles the
//! same function the proof is about: the `verus!` macro erases the spec and
//! proof parts in a normal build.
#![forbid(unsafe_code)]

use vstd::prelude::*;

verus! {

/// What one step (a setup command or a check) did, as far as the result is concerned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepOutcome {
    pub required: bool,
    /// `None` when the process did not exit normally (killed by a signal).
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub log_limit_exceeded: bool,
}

/// A step succeeded only if it exited 0 by itself, within its time and log bounds.
pub open spec fn succeeded(s: StepOutcome) -> bool {
    s.exit_code == Some(0i32) && !s.timed_out && !s.log_limit_exceeded
}

/// Invariant 1 of the spec, strengthened: a run with no required step never
/// passes, and neither does one whose checks changed tracked files in the
/// worktree (later checks would then have run against a different tree).
pub open spec fn passes(steps: Seq<StepOutcome>, worktree_unchanged: bool) -> bool {
    worktree_unchanged
    && (exists|i: int| 0 <= i < steps.len() && (#[trigger] steps[i]).required)
    && (forall|i: int| 0 <= i < steps.len() && (#[trigger] steps[i]).required ==> succeeded(steps[i]))
}

/// Returns true exactly when `passes` holds.
pub fn compute_pass(steps: &[StepOutcome], worktree_unchanged: bool) -> (pass: bool)
    ensures
        pass == passes(steps@, worktree_unchanged),
{
    let mut i: usize = 0;
    let mut any_required = false;
    let mut all_ok = true;
    while i < steps.len()
        invariant
            i <= steps@.len(),
            any_required == (exists|j: int| 0 <= j < i && (#[trigger] steps@[j]).required),
            all_ok == (forall|j: int| 0 <= j < i && (#[trigger] steps@[j]).required ==> succeeded(steps@[j])),
        decreases steps@.len() - i,
    {
        let s = &steps[i];
        let ok = match s.exit_code {
            Some(code) => code == 0 && !s.timed_out && !s.log_limit_exceeded,
            None => false,
        };
        if s.required {
            any_required = true;
            if !ok {
                all_ok = false;
            }
        }
        assert(steps@[i as int] == *s);
        i += 1;
    }
    worktree_unchanged && any_required && all_ok
}

/// What a claim added in this change did. Its test ran on the base code
/// (with the new test files copied in) and on the new code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NewClaim {
    /// The base copy was set up, and the test exited non-zero by itself,
    /// in time, with the claim's failure text in its log.
    pub failed_before: bool,
    /// The test succeeded on the new code.
    pub passed_after: bool,
}

/// What a passing run shows about the change itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Evidence {
    /// Every new claim's test failed on the old code and passes on the new.
    Shown,
    /// No new claim; the agent wrote why there is nothing to show.
    NotShown,
    /// The repo has no claims.toml, at the base or the new code.
    NotSetUp,
}

pub open spec fn all_new_pass_after(new: Seq<NewClaim>) -> bool {
    forall|i: int| 0 <= i < new.len() ==> (#[trigger] new[i]).passed_after
}

pub open spec fn all_new_fail_before(new: Seq<NewClaim>) -> bool {
    forall|i: int| 0 <= i < new.len() ==> (#[trigger] new[i]).failed_before
}

pub open spec fn all_hold(kept: Seq<bool>) -> bool {
    forall|i: int| 0 <= i < kept.len() ==> #[trigger] kept[i]
}

/// The run's outcome, `None` meaning fail. A run never passes unless the
/// checks pass and every claim's test passes on the new code. With a
/// claims.toml, it shows the change only when there is at least one new
/// claim and every one failed before; with none, it passes only on a
/// written reason. A repo with no claims.toml passes as not set up.
pub open spec fn outcome(
    checks_pass: bool,
    set_up: bool,
    new: Seq<NewClaim>,
    kept: Seq<bool>,
    reason: bool,
) -> Option<Evidence> {
    if !checks_pass || !all_new_pass_after(new) || !all_hold(kept) {
        None
    } else if !set_up {
        if new.len() == 0 && kept.len() == 0 { Some(Evidence::NotSetUp) } else { None }
    } else if new.len() > 0 {
        if all_new_fail_before(new) { Some(Evidence::Shown) } else { None }
    } else if reason {
        Some(Evidence::NotShown)
    } else {
        None
    }
}

/// Returns exactly `outcome`. Verus specifies `len`, not `is_empty`.
#[allow(clippy::len_zero)]
pub fn compute_outcome(
    checks_pass: bool,
    set_up: bool,
    new: &[NewClaim],
    kept: &[bool],
    reason: bool,
) -> (r: Option<Evidence>)
    ensures
        r == outcome(checks_pass, set_up, new@, kept@, reason),
{
    let mut i: usize = 0;
    let mut after = true;
    let mut before = true;
    while i < new.len()
        invariant
            i <= new@.len(),
            after == (forall|j: int| 0 <= j < i ==> (#[trigger] new@[j]).passed_after),
            before == (forall|j: int| 0 <= j < i ==> (#[trigger] new@[j]).failed_before),
        decreases new@.len() - i,
    {
        let p = &new[i];
        if !p.passed_after {
            after = false;
        }
        if !p.failed_before {
            before = false;
        }
        assert(new@[i as int] == *p);
        i += 1;
    }
    let mut k: usize = 0;
    let mut hold = true;
    while k < kept.len()
        invariant
            k <= kept@.len(),
            hold == (forall|j: int| 0 <= j < k ==> #[trigger] kept@[j]),
        decreases kept@.len() - k,
    {
        if !kept[k] {
            hold = false;
        }
        k += 1;
    }
    if !checks_pass || !after || !hold {
        None
    } else if !set_up {
        if new.len() == 0 && kept.len() == 0 { Some(Evidence::NotSetUp) } else { None }
    } else if new.len() > 0 {
        if before { Some(Evidence::Shown) } else { None }
    } else if reason {
        Some(Evidence::NotShown)
    } else {
        None
    }
}

/// The property that matters most, stated on its own: "shown" means every
/// new claim really failed before and passes after, and nothing else broke.
pub proof fn shown_means_shown(
    checks_pass: bool,
    set_up: bool,
    new: Seq<NewClaim>,
    kept: Seq<bool>,
    reason: bool,
)
    requires
        outcome(checks_pass, set_up, new, kept, reason) == Some(Evidence::Shown),
    ensures
        checks_pass,
        set_up,
        new.len() > 0,
        all_new_fail_before(new),
        all_new_pass_after(new),
        all_hold(kept),
{
}

/// Any passing outcome needs the checks to pass and every kept claim to hold.
pub proof fn any_pass_needs_checks(
    checks_pass: bool,
    set_up: bool,
    new: Seq<NewClaim>,
    kept: Seq<bool>,
    reason: bool,
)
    requires
        outcome(checks_pass, set_up, new, kept, reason).is_some(),
    ensures
        checks_pass,
        all_hold(kept),
        all_new_pass_after(new),
        set_up || (new.len() == 0 && kept.len() == 0),
        (set_up && new.len() == 0) ==> reason,
{
}

} // verus!

#[cfg(test)]
mod tests {
    use super::*;

    fn step(required: bool, exit_code: Option<i32>, timed_out: bool) -> StepOutcome {
        StepOutcome {
            required,
            exit_code,
            timed_out,
            log_limit_exceeded: false,
        }
    }

    #[test]
    fn empty_and_optional_only_runs_fail() {
        assert!(!compute_pass(&[], true));
        assert!(!compute_pass(&[step(false, Some(0), false)], true));
    }

    #[test]
    fn optional_failure_does_not_fail_the_run() {
        assert!(compute_pass(
            &[step(true, Some(0), false), step(false, Some(1), false)],
            true
        ));
    }

    #[test]
    fn any_required_problem_fails_the_run() {
        let ok = step(true, Some(0), false);
        assert!(!compute_pass(&[ok, step(true, Some(1), false)], true));
        assert!(!compute_pass(&[step(true, None, false), ok], true));
        assert!(!compute_pass(&[ok, step(true, Some(0), true)], true));
        let overflow = StepOutcome {
            log_limit_exceeded: true,
            ..ok
        };
        assert!(!compute_pass(&[ok, overflow], true));
        assert!(
            !compute_pass(&[ok], false),
            "a changed worktree fails the run"
        );
    }
}
