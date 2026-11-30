//! RFC 3339 timestamps from Unix milliseconds, without a date library.

/// The last millisecond of 9999-12-31, the largest instant with a 4-digit year.
pub const MAX_UNIX_MS: u64 = 253_402_300_799_999;

/// Formats milliseconds since the Unix epoch as an RFC 3339 UTC timestamp.
pub fn rfc3339_utc(unix_ms: u64) -> Option<String> {
    if unix_ms > MAX_UNIX_MS {
        return None;
    }
    let millis = unix_ms % 1000;
    let secs = unix_ms / 1000;
    let days = secs / 86_400;
    let sod = secs % 86_400;
    let (hour, minute, second) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    let (year, month, day) = civil_from_days(days);
    assert!((1970..=9999).contains(&year));
    assert!((1..=12).contains(&month) && (1..=31).contains(&day));
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    ))
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
/// Howard Hinnant's algorithm, restricted to non-negative day counts.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn epoch() {
        assert_eq!(rfc3339_utc(0).as_deref(), Some("1970-01-01T00:00:00.000Z"));
    }

    #[test]
    fn known_instant() {
        assert_eq!(
            rfc3339_utc(1_700_000_000_123).as_deref(),
            Some("2023-11-14T22:13:20.123Z")
        );
    }

    #[test]
    fn leap_days() {
        // 2000-02-29T00:00:00Z = 951782400
        assert_eq!(
            rfc3339_utc(951_782_400_000).as_deref(),
            Some("2000-02-29T00:00:00.000Z")
        );
        assert_eq!(
            rfc3339_utc(951_868_800_000).as_deref(),
            Some("2000-03-01T00:00:00.000Z")
        );
        // 2024-02-29T12:00:00Z = 1709208000
        assert_eq!(
            rfc3339_utc(1_709_208_000_000).as_deref(),
            Some("2024-02-29T12:00:00.000Z")
        );
        // 2100 is not a leap year: 2100-02-28 + 1 day = 2100-03-01 (4107542400 = 2100-03-01)
        assert_eq!(
            rfc3339_utc(4_107_542_400_000 - 1).as_deref(),
            Some("2100-02-28T23:59:59.999Z")
        );
        assert_eq!(
            rfc3339_utc(4_107_542_400_000).as_deref(),
            Some("2100-03-01T00:00:00.000Z")
        );
    }

    #[test]
    fn bounds() {
        assert_eq!(
            rfc3339_utc(MAX_UNIX_MS).as_deref(),
            Some("9999-12-31T23:59:59.999Z")
        );
        assert_eq!(rfc3339_utc(MAX_UNIX_MS + 1), None);
        assert_eq!(rfc3339_utc(u64::MAX), None);
    }
}
