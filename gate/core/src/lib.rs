//! Pure core of the vibecheck gate. It never calls the OS: every effect goes
//! through the traits in [`traits`].
#![forbid(unsafe_code)]

pub mod claims;
pub mod evidence;
pub mod gate;
pub mod graph;
pub mod limits;
pub mod load;
pub mod policy;
pub mod report;
pub mod state;
pub mod strength;
pub mod traits;

#[cfg(any(test, feature = "testkit"))]
pub mod testkit;

#[cfg(test)]
mod sim;
