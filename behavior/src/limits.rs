//! Every input has a bound (TigerStyle). A run that would cross one stops with
//! an error, or marks the affected input as not compared; it never truncates
//! silently and then compares what is left.

/// Inputs in one comparison, after duplicates are dropped.
pub const MAX_INPUTS: usize = 10_000;
/// One input's canonical JSON.
pub const MAX_INPUT_BYTES: usize = 64 * 1024;
/// stdout or stderr of one harness run, and one batch output file.
pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;
/// A config file, a claims file, a harness file, an input file.
pub const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Runs of each version on each input, to find noise.
pub const MIN_REPEAT: u32 = 2;
pub const MAX_REPEAT: u32 = 5;
pub const MAX_TIMEOUT_SECS: u64 = 3600;
pub const MAX_HARNESS_FILES: usize = 64;
pub const MAX_SETUP_STEPS: usize = 16;
pub const MAX_INPUT_SOURCES: usize = 32;
pub const MAX_NORMALIZERS: usize = 64;
pub const MAX_CLAIMS: usize = 512;
/// Path segments in one observation or pattern, and nodes walked per compare.
pub const MAX_PATH_DEPTH: usize = 64;
pub const MAX_NODES: usize = 200_000;
/// Files a run may leave in its scratch directory or the copy.
pub const MAX_SIDE_EFFECT_FILES: usize = 2_000;
/// Values kept in the report per difference, so a huge body stays readable.
pub const REPORT_VALUE_CHARS: usize = 400;
/// Differences listed per input in the plain-words report (all are counted).
pub const REPORT_DIFFS_PER_INPUT: usize = 8;
/// Fewest fully compared inputs that can earn `shown_broadly` (contract).
pub const SHOWN_BROADLY_INPUTS: usize = 100;
