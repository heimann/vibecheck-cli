//! The pure part of vibecheck-behavior: parsing the setup and claims,
//! generating inputs, normalizing and comparing observations, and judging
//! each difference. Evidence readers (the core) use [`judge::recompute`] to
//! recompute a comparison's counts and differences from its logs alone.
//!
//! Nothing here reaches the OS; the `vibecheck-behavior` binary in `bin/`
//! does that. `tests/purity.rs` keeps it so.
#![forbid(unsafe_code)]

pub mod claims;
pub mod compare;
pub mod config;
pub mod inputs;
pub mod json;
pub mod judge;
pub mod limits;
