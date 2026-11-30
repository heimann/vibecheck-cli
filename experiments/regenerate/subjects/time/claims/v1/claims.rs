use subject::*;

#[test]
fn formats_utc_millis() {
    assert_eq!(rfc3339_utc(0).unwrap(), "1970-01-01T00:00:00.000Z");
    // 2026-11-27T14:21:42Z, from this repo's first commit.
    assert_eq!(
        rfc3339_utc(1_795_789_302_000).unwrap(),
        "2026-11-27T14:21:42.000Z"
    );
}

#[test]
fn leap_days() {
    assert_eq!(
        rfc3339_utc(951_827_696_789).unwrap(),
        "2000-02-29T12:34:56.789Z"
    );
}

#[test]
fn four_digit_years_only() {
    assert_eq!(rfc3339_utc(MAX_UNIX_MS).unwrap(), "9999-12-31T23:59:59.999Z");
    assert_eq!(rfc3339_utc(MAX_UNIX_MS + 1), None);
}
