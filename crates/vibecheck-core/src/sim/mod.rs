//! Deterministic simulation testing (spec, "Engineering standards"). The
//! simulator implements the four traits from one seed and injects the faults
//! the spec lists; every run is checked against invariants 1 to 6, and every
//! failure reproduces from its seed. Test-only: nothing here ships.

pub mod rng;
pub mod scenario;
pub mod world;

#[cfg(test)]
mod tests;
