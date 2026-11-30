use std::collections::BTreeSet;

use super::scenario::{run_seed, run_seed_with, Report};
use super::world::Fault;

/// Seeds that broke an invariant on the phase 1 code (origin/main 592fe21),
/// one or two per kind of failure, kept for good.
/// A seed names a scenario only for this simulator; if the simulator's draws
/// change, re-find seeds for the same failures rather than drop them.
const REGRESSIONS: &[u64] = &[
    11,   // run log append failed after publishing: exit 4 beside a valid bundle
    125,  // the same, after a check edited the tree
    28,   // git worktree add failed halfway: worktree left, path never printed
    171,  // the same, with a different half-made tree
    155,  // clock jumped past year 9999: assertion abort instead of an error
    538,  // crash while renaming staging: a whole signed bundle left in staging
    704,  // the same, inside the repo's .vibecheck/out
    1261, // trash dir half removed: a signed bundle left without its logs
    847,  // a rule ignoring fails_with called a crashing old-code run "shown"
    1772, // a rule ignoring a kept claim's old test let a weakened test hide a break
];

/// Seeds per `cargo test`. `VIBECHECK_SIM_SEEDS` and `VIBECHECK_SIM_START`
/// run more, or a different range, such as before a release.
const DEFAULT_SEEDS: u64 = 2000;

#[allow(clippy::disallowed_methods)] // test configuration, not the core
fn env_u64(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

fn run_caught(seed: u64) -> Result<Report, String> {
    std::panic::catch_unwind(|| run_seed(seed)).unwrap_or_else(|_| {
        Err(format!(
            "seed {seed}: the core panicked (an assertion failed)"
        ))
    })
}

#[test]
fn regression_seeds_hold() {
    for &seed in REGRESSIONS {
        run_caught(seed).unwrap();
    }
}

#[test]
fn many_seeds_hold_every_invariant() {
    let start = env_u64("VIBECHECK_SIM_START", 0);
    let count = env_u64("VIBECHECK_SIM_SEEDS", DEFAULT_SEEDS);
    let mut failures = Vec::new();
    let mut faults = BTreeSet::new();
    let mut exits = BTreeSet::new();
    let mut outcomes = BTreeSet::new();
    for seed in start..start + count {
        match run_caught(seed) {
            Ok(r) => {
                faults.extend(r.faults);
                exits.insert(r.exit);
                outcomes.insert(r.outcome);
            }
            Err(e) => failures.push(e.lines().next().unwrap_or_default().to_string()),
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {count} seeds failed; first ones:\n{}",
        failures.len(),
        failures[..failures.len().min(10)].join("\n")
    );
    if count >= DEFAULT_SEEDS {
        // The simulator is only worth something if it reaches every fault and ending.
        let all = [
            Fault::Crash,
            Fault::Interrupt,
            Fault::ClockJump,
            Fault::OpError,
            Fault::PartialWrite,
            Fault::DiskFullMidLog,
            Fault::Hang,
            Fault::Killed,
            Fault::SignalExit,
            Fault::LogLimit,
            Fault::EditsTree,
            Fault::RenameFails,
            Fault::WorktreeAddFails,
            Fault::WorktreeRemoveFails,
        ];
        let missing: Vec<_> = all.iter().filter(|f| !faults.contains(f)).collect();
        assert!(missing.is_empty(), "never injected: {missing:?}");
        for o in ["shown", "not shown", "not set up", "claims fail"] {
            assert!(outcomes.contains(o), "no seed ended with {o}: {outcomes:?}");
        }
        for exit in [Some(0), Some(1), Some(2), Some(3), Some(4), Some(130), None] {
            assert!(exits.contains(&exit), "no seed ended with exit {exit:?}");
        }
    }
}

#[test]
fn a_seed_reproduces_exactly() {
    for seed in [1, 42, 977] {
        assert_eq!(run_seed(seed), run_seed(seed));
    }
}

/// The checker itself must catch a false pass: with a runner that reports
/// success no matter what, some seed has to fail invariant 1.
#[test]
fn checker_catches_a_lying_runner() {
    let caught = (0..300)
        .filter_map(|s| run_seed_with(s, true).err())
        .find(|e| e.contains("invariant 1"));
    assert!(caught.is_some(), "a lying runner went unnoticed");
}

#[test]
#[ignore = "debugging aid: VIBECHECK_SIM_DEBUG=<seed> cargo test -p vibecheck-core debug_seed -- --ignored --nocapture"]
fn debug_seed() {
    let seed = env_u64("VIBECHECK_SIM_DEBUG", 0);
    super::scenario::debug(seed);
}

/// The simulator as a property, so `vibecheck-sim run` can back the claim
/// that verify keeps invariants 1 to 6 under every fault with evidence: how
/// many seeds ran, which ones, and which faults and endings they reached.
/// Each case is one seed; a failing seed shrinks toward a smaller one and is
/// kept in `simulation/vibecheck.sim-regressions.jsonl`.
#[test]
fn prop_verify_keeps_its_invariants_under_faults() {
    vibecheck_sim::host::check("verify-keeps-invariants", |g| {
        let seed = g.u64_in(0, u64::MAX);
        g.note(format!("simulator seed {seed}"));
        let r = run_caught(seed)?;
        for f in &r.faults {
            g.label(&format!("fault:{f:?}"));
        }
        let exit = r.exit.map_or("crashed".to_string(), |c| c.to_string());
        g.label(&format!("exit:{exit}"));
        Ok(())
    });
}
