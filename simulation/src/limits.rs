//! Upper bounds on everything a runner or a regressions file can send.
//! Going past one is an error that fails the run, never a silent cut.

pub const MAX_REPORT_LINES: usize = 200_000;
pub const MAX_LINE_BYTES: usize = 256 * 1024;
pub const MAX_PROPERTIES: usize = 1_000;
pub const MAX_NAME_BYTES: usize = 200;
pub const MAX_LABELS: usize = 256;
pub const MAX_LABEL_BYTES: usize = 128;
pub const MAX_INPUT_BYTES: usize = 16 * 1024;
pub const MAX_MESSAGE_BYTES: usize = 16 * 1024;
pub const MAX_REPLAY_BYTES: usize = 64 * 1024;
pub const MAX_REGRESSIONS: usize = 10_000;
pub const MAX_CASES: u64 = 10_000_000;
pub const MAX_COVER_RULES: usize = 64;
/// Draws one case may make in the Rust harness.
pub const MAX_DRAWS: usize = 1 << 20;
/// Property runs tried while shrinking one failure.
pub const DEFAULT_MAX_SHRINKS: u64 = 2_000;
