//! The adversarial reviewer. It breaks the code a change added, one small
//! edit at a time, runs each claim's test against every break, and records
//! which breaks the test noticed. Like the core, it never calls the OS: every
//! effect goes through `vibecheck_core::traits`.
#![forbid(unsafe_code)]

pub mod claims;
pub mod classify;
pub mod diff;
pub mod findings;
pub mod limits;
pub mod mutate;
pub mod packet;
pub mod plan;
pub mod probe;
pub mod record;
pub mod report;
pub mod review;
pub mod work;
