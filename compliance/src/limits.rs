//! Upper bounds on what one pack holds (TigerStyle). Exceeding one stops the
//! export with an error; nothing is silently left out.

/// Commits in the exported range.
pub const MAX_COMMITS: usize = 10_000;
/// Distinct bundles found in the repository.
pub const MAX_BUNDLES: usize = 10_000;
/// All evidence bytes copied into one pack.
pub const MAX_PACK_BYTES: u64 = 4 * 1024 * 1024 * 1024;
/// Files written into one pack.
pub const MAX_PACK_FILES: usize = 200_000;
/// The control catalog compiled into the binary.
pub const MAX_CONTROLS: usize = 512;
/// Contract evidence records found at the head.
pub const MAX_RECORDS: usize = 20_000;
/// Earlier versions of one run's `receipt.json` read from history.
pub const MAX_RECEIPT_VERSIONS: usize = 64;
