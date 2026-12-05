//! The reviewer's bounds (TigerStyle). Exceeding one is an error or a
//! recorded "not probed", never a silent truncation.

/// Deliberate breaks tried in one review unless `--max-mutants` says otherwise.
pub const DEFAULT_MAX_MUTANTS: usize = 40;
pub const MAX_MUTANTS: usize = 400;
/// Candidate breaks collected before sampling; more is recorded, not dropped silently.
pub const MAX_CANDIDATES: usize = 20_000;
pub const MAX_PROMISES: usize = 256;
pub const MAX_PROMISES_BYTES: u64 = 256 * 1024;
pub const MAX_REVIEW_TOML_BYTES: u64 = 256 * 1024;
/// The `--guide` file.
pub const MAX_GUIDE_FILE_BYTES: u64 = 64 * 1024;
pub const MAX_ANSWERS: usize = 1024;
pub const MAX_ANSWER_BYTES: usize = 2048;
pub const MAX_SOURCE_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_LINE_BYTES: usize = 1024;
pub const MAX_DIFF_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_CHANGED_FILES: usize = 10_000;
pub const MAX_REVIEW_BYTES: u64 = 32 * 1024 * 1024;
/// Whole review, all runs included.
pub const MAX_REVIEW_SECS: u64 = 3 * 3600;
/// A mutant's run may take this many times its promise's clean run, plus slack.
pub const MUTANT_TIME_FACTOR: u64 = 5;
pub const MUTANT_TIME_SLACK_MS: u64 = 20_000;
pub const MAX_READING_BYTES: u64 = 256 * 1024;
pub const MAX_PACKET_SOURCE_BYTES: usize = 128 * 1024;
pub const DEFAULT_PROMISE_TIMEOUT_SECS: u64 = 900;
