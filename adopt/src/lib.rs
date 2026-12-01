//! `vibecheck adopt`: reads a repo's GitHub Actions workflows, turns their
//! jobs into vibecheck checks, compares CI and vibecheck on the same code,
//! and says, with the runs as evidence, when each CI job is safe to switch
//! off. Pure like the core: every effect goes through the core's traits and
//! `traits::Host`, which the shell implements.
#![forbid(unsafe_code)]

pub mod agents;
pub mod ci_results;
pub mod compare;
pub mod config;
pub mod github;
pub mod limits;
pub mod other_ci;
pub mod replay_db;
pub mod report;
pub mod run;
pub mod traits;
pub mod translate;
pub mod workflow;
pub mod yaml;
