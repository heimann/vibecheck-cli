//! Property and simulation evidence for vibecheck.
//!
//! A property runner in any language (this crate's harness, fast-check,
//! StreamData) writes the report format in [`report`]. The `vibecheck-sim`
//! driver runs it, copies every report line into its log, and judges the run
//! with [`judge`]. Readers of a `simulation` evidence record recompute the
//! record's numbers with [`judge::summarize`] from that log alone.
//!
//! Everything here is pure except [`host`], which reads the driver's
//! environment and appends to the report file.
#![forbid(unsafe_code)]

pub mod digest;
pub mod judge;
pub mod limits;
pub mod prop;
pub mod regressions;
pub mod report;

#[cfg(feature = "host")]
pub mod host;

pub use prop::Gen;
