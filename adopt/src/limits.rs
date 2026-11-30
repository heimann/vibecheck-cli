//! Bounds on every input `vibecheck adopt` reads.

/// One workflow or action file.
pub const MAX_WORKFLOW_BYTES: u64 = 512 * 1024;
pub const MAX_YAML_NODES: usize = 100_000;
pub const MAX_ANCHORS: usize = 4096;
/// Templates a GitLab job's `extends` may reach.
pub const MAX_EXTENDS: usize = 64;
pub const MAX_WORKFLOWS: usize = 64;
pub const MAX_JOBS: usize = 256;
pub const MAX_STEPS: usize = 256;
/// One response from GitHub's API.
pub const MAX_GITHUB_BYTES: u64 = 32 * 1024 * 1024;
/// One GitLab job's raw log, read to name the command it failed at.
pub const MAX_CI_LOG_BYTES: u64 = 64 * 1024 * 1024;
/// Files a GitLab CI config may include, counting nested includes.
pub const MAX_INCLUDES: usize = 64;
/// CI runs read from GitHub, newest first.
pub const DEFAULT_RUNS: usize = 100;
pub const MAX_RUNS: usize = 1000;
/// Runs whose jobs are fetched: only runs on code vibecheck also ran.
pub const MAX_COMPARED_RUNS: usize = 200;
pub const MAX_REPLAYS: usize = 50;
/// Replays committed under `.vibecheck/adopt/` that adopt reads back.
pub const MAX_REPLAYED_DIRS: usize = 1000;
/// Agreeing runs a job needs before it is safe to switch off.
pub const DEFAULT_NEED: usize = 5;
pub const MAX_NEED: usize = 1000;
pub const MAX_AGENTS_BYTES: u64 = 1024 * 1024;
/// Default timeouts for translated steps, when CI gives none.
pub const DEFAULT_CHECK_SECS: u64 = 900;
pub const DEFAULT_SETUP_SECS: u64 = 600;

/// Top-level entries read when looking for the repo's license header.
pub const MAX_TOP_LEVEL_FILES: usize = 1024;
/// Bytes read of each file that may carry it.
pub const MAX_HEADER_SOURCE_BYTES: u64 = 256 * 1024;
