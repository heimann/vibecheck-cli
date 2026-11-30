//! RFC 3339 timestamps from Unix milliseconds, without a date library.

/// The last millisecond of 9999-12-31, the largest instant with a 4-digit year.
pub const MAX_UNIX_MS: u64 = 253_402_300_799_999;

/// Formats milliseconds since the Unix epoch as an RFC 3339 UTC timestamp.
pub fn rfc3339_utc(unix_ms: u64) -> Option<String> {
    todo!("regenerate from the claims: {unix_ms}")
}
