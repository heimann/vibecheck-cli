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
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    ))
}

/// Howard Hinnant's days-to-civil algorithm, for non-negative day counts.
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    // Shift the epoch to 0000-03-01 so leap days fall at the end of a year.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(ms: u64) -> String {
        rfc3339_utc(ms).unwrap()
    }

    #[test]
    fn epoch_and_examples() {
        assert_eq!(f(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(f(1), "1970-01-01T00:00:00.001Z");
        assert_eq!(f(86_399_999), "1970-01-01T23:59:59.999Z");
        assert_eq!(f(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
    }

    #[test]
    fn leap_days() {
        assert_eq!(f(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(f(951_868_800_000), "2000-03-01T00:00:00.000Z");
        assert_eq!(f(1_709_164_800_000), "2024-02-29T00:00:00.000Z");
        // 2100 is not a leap year.
        assert_eq!(f(4_107_542_400_000), "2100-03-01T00:00:00.000Z");
        assert_eq!(f(4_107_542_399_999), "2100-02-28T23:59:59.999Z");
    }

    #[test]
    fn bounds() {
        assert_eq!(f(MAX_UNIX_MS), "9999-12-31T23:59:59.999Z");
        assert_eq!(rfc3339_utc(MAX_UNIX_MS + 1), None);
        assert_eq!(rfc3339_utc(u64::MAX), None);
    }

    #[test]
    fn days_roundtrip() {
        // Cross-check against a naive day-by-day walk.
        let (mut y, mut m, mut d) = (1970u64, 1u64, 1u64);
        let max_days = MAX_UNIX_MS / 86_400_000;
        for days in 0..=max_days {
            assert_eq!(civil_from_days(days), (y, m, d));
            let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
            let dim = match m {
                2 if leap => 29,
                2 => 28,
                4 | 6 | 9 | 11 => 30,
                _ => 31,
            };
            d += 1;
            if d > dim {
                d = 1;
                m += 1;
                if m > 12 {
                    m = 1;
                    y += 1;
                }
            }
        }
    }
}
