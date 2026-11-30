//! RFC 3339 timestamps from Unix milliseconds, without a date library.

/// The last millisecond of 9999-12-31, the largest instant with a 4-digit year.
pub const MAX_UNIX_MS: u64 = 253_402_300_799_999;

/// Converts days since 1970-01-01 to a (year, month, day) civil date.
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

/// Formats milliseconds since the Unix epoch as an RFC 3339 UTC timestamp.
pub fn rfc3339_utc(unix_ms: u64) -> Option<String> {
    if unix_ms > MAX_UNIX_MS {
        return None;
    }
    let millis = unix_ms % 1000;
    let secs = unix_ms / 1000;
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (hour, minute, second) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let (year, month, day) = civil_from_days(days);
    assert!(year <= 9999);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(ms: u64) -> String {
        rfc3339_utc(ms).unwrap()
    }

    #[test]
    fn epoch_and_known() {
        assert_eq!(f(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(f(1), "1970-01-01T00:00:00.001Z");
        assert_eq!(f(1_700_000_000_123), "2023-11-14T22:13:20.123Z");
        assert_eq!(f(86_399_999), "1970-01-01T23:59:59.999Z");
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
    fn day_by_day_consistency() {
        // Walk every day and check dates advance by exactly one.
        let mut prev = civil_from_days(0);
        let last_day = MAX_UNIX_MS / 86_400_000;
        for d in 1..=last_day {
            let cur = civil_from_days(d);
            let (py, pm, pd) = prev;
            let leap = (py % 4 == 0 && py % 100 != 0) || py % 400 == 0;
            let dim = [31, if leap { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
            let expected = if pd < dim[(pm - 1) as usize] {
                (py, pm, pd + 1)
            } else if pm < 12 {
                (py, pm + 1, 1)
            } else {
                (py + 1, 1, 1)
            };
            assert_eq!(cur, expected, "day {d}");
            prev = cur;
        }
        assert_eq!(prev, (9999, 12, 31));
    }
}
