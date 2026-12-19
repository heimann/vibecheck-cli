//! The pure core of vibecheck. It never calls the OS: every effect goes
//! through the traits in [`traits`], and `clippy.toml` in this crate denies
//! the std APIs that would bypass them.
#![forbid(unsafe_code)]

pub mod bundle;
pub mod change;
pub mod claims;
pub mod config;
pub mod decisions;
pub mod digest;
pub mod evidence;
pub mod flow;
pub mod keys;
pub mod limits;
pub mod receipt;
pub mod screen;
pub mod session;
pub mod time;
pub mod traits;
pub mod validate;
pub mod verdict;
pub mod verus_log;

#[cfg(test)]
mod sim;
