//! Explicit upper bounds (TigerStyle). Going past one is an error that
//! refuses the change, never a silent truncation.

pub const MAX_CLAIMS_BYTES: u64 = 256 * 1024;
pub const MAX_CLAIMS: usize = 512;
pub const MAX_ID_BYTES: usize = 64;
pub const MAX_SAYS_BYTES: usize = 2048;
pub const MAX_PATTERNS: usize = 256;
pub const MAX_PATTERN_BYTES: usize = 512;
pub const MAX_NEEDS: usize = 64;
pub const MAX_COMMAND_BYTES: usize = 4096;
pub const MAX_TIMEOUT_SECS: u64 = 3600;
pub const MAX_TREE_FILES: usize = 200_000;
pub const MAX_RECORDS: usize = 20_000;
pub const MAX_RECORD_BYTES: u64 = 1024 * 1024;
/// A review lists a log and a patch per mutant, plus its clean run.
pub const MAX_LOGS_PER_RECORD: usize = 2 * MAX_MUTANTS + 1;
pub const MAX_LOG_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_NOT_PROVEN: usize = 64;
pub const MAX_TEXT_BYTES: usize = 4096;
pub const MAX_MUTANTS: usize = 1024;
pub const MAX_DIFFERENCES: usize = 100_000;
pub const MAX_SAMPLES: usize = 20;
pub const MAX_SIGNATURES: usize = 8;
pub const MAX_POLICY_BYTES: u64 = 256 * 1024;
pub const MAX_RULES: usize = 256;
pub const MAX_KEYS: usize = 64;
pub const MAX_APPROVALS: usize = 1024;
pub const MAX_APPROVAL_ITEMS: usize = 1024;
pub const MAX_APPROVAL_BYTES: u64 = 256 * 1024;
pub const MAX_BUNDLES: usize = 4096;
pub const MAX_STATE_BYTES: u64 = 16 * 1024 * 1024;
/// Earlier live versions remembered as rollback targets.
pub const MAX_HISTORY: usize = 64;
pub const MAX_REASONS: usize = 256;
pub const MAX_UPDATES: usize = 64;
