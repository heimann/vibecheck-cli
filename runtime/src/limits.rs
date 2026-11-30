//! Explicit upper bounds. Exceeding one refuses the input, never truncates it.

pub const MAX_CLAIMS_FILE_BYTES: u64 = 64 * 1024;
pub const MAX_EVIDENCE_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_EVIDENCE_FILES: usize = 1024;
pub const MAX_CLAIMS: usize = 256;
pub const MAX_KEYS: usize = 16;
pub const MAX_PROBES: usize = 32;
pub const MAX_ID_BYTES: usize = 64;
pub const MAX_TEXT_BYTES: usize = 1024;
pub const MAX_OBSERVATIONS: usize = 100_000;
