#![cfg(test)]

use super::world::{Config, Sim, Stats};

/// Seeds that once failed; they run first, every time.
const REGRESSIONS: &[u64] = &[];

fn seeds() -> u64 {
    std::option_env!("VIBECHECK_GATE_SIM_SEEDS")
        .and_then(|s| s.parse().ok())
        .unwrap_or(60)
}

const REAL: Config = Config {
    agents: 8,
    steps: 150,
    trust: "countersigned",
};

fn run(seed: u64, cfg: &Config) -> Result<Sim, String> {
    let mut sim = Sim::new(seed, cfg)?;
    sim.run(cfg.steps)
        .map_err(|e| format!("seed {seed}: {e}"))?;
    Ok(sim)
}

#[test]
fn many_agents_never_ship_what_the_claims_do_not_prove() {
    let mut total = Stats::new();
    for seed in REGRESSIONS.iter().copied().chain(0..seeds()) {
        let sim = match run(seed, &REAL) {
            Ok(sim) => sim,
            Err(e) => panic!("{e}"),
        };
        for (k, v) in sim.stats {
            *total.entry(k).or_default() += v;
        }
    }
    let report: Vec<String> = total.iter().map(|(k, v)| format!("{v:>7}  {k}")).collect();
    // Test output: run with --nocapture to see what the agents did.
    #[allow(clippy::disallowed_macros)]
    {
        println!("{}", report.join("\n"));
    }
    let got = |k: &str| total.get(k).copied().unwrap_or(0);
    // The gate is not just refusing everything, and every attack was tried.
    assert!(got("shipped: Honest") > 0);
    assert!(got("rolled back") > 0);
    for k in [
        "stopped by missing evidence: Sloppy",
        "stopped by trust level: Liar",
        "stopped by claim and code identity: Liar",
        "stopped by signatures: Forger",
        "stopped by receipts: Forger",
        "stopped by owner approval: Tamperer",
        "stopped by evidence kept: Deleter",
        "refused: Sloppy",
        "refused: Liar",
        "refused: Forger",
        "refused: Tamperer",
        "refused: Deleter",
        "refused: Honest (stale base)",
        "forger edited a countersigned broken record",
        "tamperer tried three policy attacks",
        "rollback failed, will retry",
        "deploy failed, nothing went live",
    ] {
        assert!(got(k) > 0, "never happened: {k}");
    }
}

#[test]
fn same_seed_same_history() {
    let a = run(7, &REAL).unwrap();
    let b = run(7, &REAL).unwrap();
    assert_eq!(a.fingerprint(), b.fingerprint());
}

/// The invariants have teeth: with a policy that trusts self-signed
/// evidence, a lying agent's bug goes live and the simulator says so.
#[test]
fn a_loose_policy_is_caught() {
    let loose = Config {
        trust: "self-signed",
        ..REAL
    };
    let caught = (0..20).any(|seed| {
        run(seed, &loose)
            .err()
            .is_some_and(|e| e.contains("bug its test catches"))
    });
    assert!(
        caught,
        "a liar's bug never went live under a self-signed policy"
    );
}
