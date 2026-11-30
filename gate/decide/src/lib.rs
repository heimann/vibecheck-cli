//! The gate's decision: may this exact code go live?
//!
//! A bug here would put unproven code in production, so it is proved with
//! Verus (`scripts/verus-verify.sh`). Everything that gathers the facts lives
//! in `vibecheck-gate-core`; this crate only turns facts into a state per
//! claim and a yes or no, and proves that "yes" needs every fact to be good.
#![forbid(unsafe_code)]
// The proved code stays inside what Verus checks: `Vec` views, explicit
// matches and `len() == 0`, and one loop nest whose invariants must sit
// together. Clippy's rewrites of these are outside that subset.
#![allow(
    clippy::ptr_arg,
    clippy::too_many_lines,
    clippy::match_like_matches_macro,
    clippy::len_zero
)]

use vstd::prelude::*;

verus! {

/// A claim's state at one tree (contract 1). `Retired` claims are not in
/// the tree being asked about, so they never reach this crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimState {
    Holds,
    Weak,
    Broken,
    Stale,
    Unproven,
    Blocked,
}

/// What the evidence for one claim says, before `needs` are considered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClaimFacts {
    /// A valid record at this claim and these dependencies says it does not hold.
    pub broken: bool,
    /// Every strength the claim and the policy require is carried by a valid
    /// holding record at the trust the policy requires.
    pub labels_met: bool,
    /// Some valid record at this claim and these dependencies holds.
    pub any_holding: bool,
    /// Valid evidence exists for this claim id, but not for this definition
    /// or these dependencies.
    pub any_other_evidence: bool,
}

/// Broken beats everything; holding needs every required label.
pub open spec fn own_state_spec(f: ClaimFacts) -> ClaimState {
    if f.broken {
        ClaimState::Broken
    } else if f.labels_met && f.any_holding {
        ClaimState::Holds
    } else if f.any_holding {
        ClaimState::Weak
    } else if f.any_other_evidence {
        ClaimState::Stale
    } else {
        ClaimState::Unproven
    }
}

pub fn own_state(f: ClaimFacts) -> (s: ClaimState)
    ensures
        s == own_state_spec(f),
        s == ClaimState::Holds ==> !f.broken && f.labels_met,
{
    if f.broken {
        ClaimState::Broken
    } else if f.labels_met && f.any_holding {
        ClaimState::Holds
    } else if f.any_holding {
        ClaimState::Weak
    } else if f.any_other_evidence {
        ClaimState::Stale
    } else {
        ClaimState::Unproven
    }
}

pub fn is_holds(s: ClaimState) -> (r: bool)
    ensures
        r == (s == ClaimState::Holds),
{
    match s {
        ClaimState::Holds => true,
        _ => false,
    }
}

pub open spec fn needs_in_range(needs: Seq<Vec<usize>>, n: int) -> bool {
    forall|i: int, k: int|
        0 <= i < needs.len() && 0 <= k < needs[i]@.len() ==> (#[trigger] needs[i]@[k]) < n
}

/// Every claim that holds has its own evidence and every claim it needs holds.
pub open spec fn grounded(holds: Seq<bool>, own: Seq<ClaimState>, needs: Seq<Vec<usize>>) -> bool {
    forall|i: int|
        0 <= i < holds.len() && #[trigger] holds[i] ==> own[i] == ClaimState::Holds && (forall|k: int|
            0 <= k < needs[i]@.len() ==> holds[#[trigger] needs[i]@[k] as int])
}

/// Applies `needs`: a claim holds only if its own evidence holds and every
/// claim it needs holds. This is the least fixed point, so claims that need
/// each other in a cycle never hold (they are `Blocked`): nothing grounds them.
pub fn with_needs(own: &Vec<ClaimState>, needs: &Vec<Vec<usize>>) -> (out: Vec<ClaimState>)
    requires
        own.len() == needs.len(),
        needs_in_range(needs@, own.len() as int),
    ensures
        out.len() == own.len(),
        forall|i: int| 0 <= i < out.len() && #[trigger] out[i] == ClaimState::Holds ==> own[i]
            == ClaimState::Holds && (forall|k: int|
            0 <= k < needs[i]@.len() ==> out[#[trigger] needs[i]@[k] as int] == ClaimState::Holds),
        forall|i: int| 0 <= i < out.len() && #[trigger] out[i] != ClaimState::Holds ==> (if own[i]
            == ClaimState::Holds { out[i] == ClaimState::Blocked } else { out[i] == own[i] }),
{
    let n = own.len();
    let mut holds: Vec<bool> = Vec::new();
    let mut j: usize = 0;
    while j < n
        invariant
            j <= n,
            holds.len() == j,
            forall|i: int| 0 <= i < j ==> !(#[trigger] holds[i]),
        decreases n - j,
    {
        holds.push(false);
        j += 1;
    }
    // Each round settles at least one more claim or nothing changes, so
    // `n` rounds reach the fixed point; more rounds would change nothing.
    let mut round: usize = 0;
    while round < n
        invariant
            holds.len() == n,
            own.len() == n,
            needs.len() == n,
            needs_in_range(needs@, n as int),
            grounded(holds@, own@, needs@),
        decreases n - round,
    {
        let mut i: usize = 0;
        while i < n
            invariant
                holds.len() == n,
                own.len() == n,
                needs.len() == n,
                needs_in_range(needs@, n as int),
                grounded(holds@, own@, needs@),
            decreases n - i,
        {
            if !holds[i] && is_holds(own[i]) {
                let ready = all_hold(&holds, &needs[i]);
                if ready {
                    proof {
                        assert(forall|k: int| 0 <= k < needs@[i as int]@.len() ==> holds@[#[trigger] needs@[i as int]@[k] as int]);
                    }
                    let ghost before = holds@;
                    holds[i] = true;
                    proof {
                        assert forall|a: int|
                            0 <= a < holds@.len() && #[trigger] holds@[a] implies own@[a] == ClaimState::Holds && (forall|k: int|
                                0 <= k < needs@[a]@.len() ==> holds@[#[trigger] needs@[a]@[k] as int]) by {
                            if a != i as int {
                                assert(before[a]);
                                assert forall|k: int| 0 <= k < needs@[a]@.len() implies holds@[#[trigger] needs@[a]@[k] as int] by {
                                    assert(before[needs@[a]@[k] as int]);
                                }
                            } else {
                                assert forall|k: int| 0 <= k < needs@[a]@.len() implies holds@[#[trigger] needs@[a]@[k] as int] by {
                                    assert(before[needs@[a]@[k] as int]);
                                }
                            }
                        }
                    }
                }
            }
            i += 1;
        }
        round += 1;
    }
    let mut out: Vec<ClaimState> = Vec::new();
    let mut m: usize = 0;
    while m < n
        invariant
            m <= n,
            out.len() == m,
            holds.len() == n,
            own.len() == n,
            needs.len() == n,
            grounded(holds@, own@, needs@),
            forall|i: int| 0 <= i < m ==> (#[trigger] out[i] == ClaimState::Holds) == holds[i],
            forall|i: int| 0 <= i < m && !holds[i] ==> (#[trigger] out[i]) == (if own[i]
                == ClaimState::Holds { ClaimState::Blocked } else { own[i] }),
        decreases n - m,
    {
        if holds[m] {
            out.push(ClaimState::Holds);
        } else if is_holds(own[m]) {
            out.push(ClaimState::Blocked);
        } else {
            out.push(own[m]);
        }
        m += 1;
    }
    proof {
        assert forall|i: int| 0 <= i < out.len() && #[trigger] out[i] == ClaimState::Holds implies own[i]
            == ClaimState::Holds && (forall|k: int|
            0 <= k < needs[i]@.len() ==> out[#[trigger] needs[i]@[k] as int] == ClaimState::Holds) by {
            assert(holds@[i]);
            assert forall|k: int| 0 <= k < needs[i]@.len() implies out[#[trigger] needs[i]@[k] as int] == ClaimState::Holds by {
                assert(holds@[needs@[i]@[k] as int]);
            }
        }
    }
    out
}

fn all_hold(holds: &Vec<bool>, list: &Vec<usize>) -> (r: bool)
    requires
        forall|k: int| 0 <= k < list@.len() ==> (#[trigger] list@[k]) < holds.len(),
    ensures
        r == (forall|k: int| 0 <= k < list@.len() ==> holds@[#[trigger] list@[k] as int]),
{
    let mut k: usize = 0;
    while k < list.len()
        invariant
            k <= list.len(),
            forall|q: int| 0 <= q < list@.len() ==> (#[trigger] list@[q]) < holds.len(),
            forall|q: int| 0 <= q < k ==> holds@[#[trigger] list@[q] as int],
        decreases list.len() - k,
    {
        if !holds[list[k]] {
            return false;
        }
        k += 1;
    }
    true
}

/// The gate's checks other than the claims themselves. Each is true only
/// when the core established it; "can't tell" is false.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Checks {
    /// The policy carries the owner's signature, at or above the highest serial seen.
    pub policy_authentic: bool,
    /// `claims.toml` parsed and every claim's dependencies were computed.
    pub claims_readable: bool,
    /// A valid passing run bundle attests this exact tree, or the policy does not ask for one.
    pub bundle_ok: bool,
    /// Every changed protected file carries the owner's approval.
    pub protected_ok: bool,
    /// Every changed file the policy wants covered is named by some claim.
    pub coverage_ok: bool,
    /// Every claim change the policy holds for the owner carries the owner's approval.
    pub claim_changes_ok: bool,
    /// No evidence that was in the base is missing from the change.
    pub evidence_kept: bool,
    /// The change builds on what is live, so shipping it removes nobody's work.
    pub builds_on_live: bool,
    /// Every evidence record found passed its own checks; one that did not
    /// might be one that says broken.
    pub evidence_readable: bool,
}

pub open spec fn checks_ok(c: Checks) -> bool {
    c.policy_authentic && c.claims_readable && c.bundle_ok && c.protected_ok && c.coverage_ok
        && c.claim_changes_ok && c.evidence_kept && c.builds_on_live && c.evidence_readable
}

/// Ship only if every check passed, there is at least one claim, and every
/// claim holds.
pub fn may_ship(states: &[ClaimState], c: Checks) -> (ok: bool)
    ensures
        ok == (checks_ok(c) && states.len() > 0 && forall|i: int|
            0 <= i < states.len() ==> #[trigger] states[i] == ClaimState::Holds),
{
    let good = c.policy_authentic && c.claims_readable && c.bundle_ok && c.protected_ok
        && c.coverage_ok && c.claim_changes_ok && c.evidence_kept && c.builds_on_live
        && c.evidence_readable;
    if !good || states.len() == 0 {
        return false;
    }
    let mut i: usize = 0;
    while i < states.len()
        invariant
            i <= states.len(),
            forall|j: int| 0 <= j < i ==> #[trigger] states[j] == ClaimState::Holds,
        decreases states.len() - i,
    {
        if !is_holds(states[i]) {
            return false;
        }
        i += 1;
    }
    true
}

} // verus!

#[cfg(test)]
mod tests {
    use super::*;
    use ClaimState::*;

    fn facts(broken: bool, met: bool, holding: bool, other: bool) -> ClaimFacts {
        ClaimFacts {
            broken,
            labels_met: met,
            any_holding: holding,
            any_other_evidence: other,
        }
    }

    const ALL_GOOD: Checks = Checks {
        policy_authentic: true,
        claims_readable: true,
        bundle_ok: true,
        protected_ok: true,
        coverage_ok: true,
        claim_changes_ok: true,
        evidence_kept: true,
        builds_on_live: true,
        evidence_readable: true,
    };

    #[test]
    fn broken_beats_holding() {
        assert_eq!(own_state(facts(true, true, true, true)), Broken);
        assert_eq!(own_state(facts(false, true, true, false)), Holds);
        assert_eq!(own_state(facts(false, false, true, true)), Weak);
        assert_eq!(own_state(facts(false, false, false, true)), Stale);
        assert_eq!(own_state(facts(false, false, false, false)), Unproven);
        // Labels met without a holding record cannot happen, and still never holds.
        assert_eq!(own_state(facts(false, true, false, false)), Unproven);
    }

    #[test]
    fn needs_block_and_cycles_never_hold() {
        // 0 needs 1, 1 is weak; 2 and 3 need each other; 4 needs 0.
        let own = vec![Holds, Weak, Holds, Holds, Holds, Holds];
        let needs = vec![vec![1], vec![], vec![3], vec![2], vec![0], vec![]];
        let out = with_needs(&own, &needs);
        assert_eq!(out, vec![Blocked, Weak, Blocked, Blocked, Blocked, Holds]);
        // A chain listed in the worst order still settles.
        let own = vec![Holds; 4];
        let needs = vec![vec![1], vec![2], vec![3], vec![]];
        assert_eq!(with_needs(&own, &needs), vec![Holds; 4]);
    }

    #[test]
    fn ship_needs_everything() {
        assert!(may_ship(&[Holds, Holds], ALL_GOOD));
        assert!(!may_ship(&[], ALL_GOOD), "no claims is not proof");
        assert!(!may_ship(&[Holds, Blocked], ALL_GOOD));
        let bad = Checks {
            evidence_kept: false,
            ..ALL_GOOD
        };
        assert!(!may_ship(&[Holds], bad));
        let bad = Checks {
            builds_on_live: false,
            ..ALL_GOOD
        };
        assert!(!may_ship(&[Holds], bad));
        let bad = Checks {
            evidence_readable: false,
            ..ALL_GOOD
        };
        assert!(!may_ship(&[Holds], bad));
    }
}
