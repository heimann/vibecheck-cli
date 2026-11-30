//! Proofs as vibecheck evidence. `vibecheck-proof` runs a claim's proof
//! checker in a clean checkout of the committed code and turns the run into
//! a signed `vibecheck/evidence/v1` record with strength `proved`. The record
//! carries exactly what was proved (the statement, read from the source),
//! what was taken on trust, and the files it depends on, so it goes stale
//! the moment the proved code changes.
#![forbid(unsafe_code)]

pub mod claims;
pub mod git;
pub mod record;
pub mod run;
pub mod statement;
pub mod status;
pub use vibecheck_core::verus_log;
