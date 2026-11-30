use subject::*;

const SAMPLE: &[u8] = b"3\t1\tsrc/a.rs\0-\t-\timg.png\x000\t2\tvibecheck.toml\0";

#[test]
fn sums_text_and_binary() {
    let c = parse_numstat(SAMPLE).unwrap();
    assert_eq!((c.insertions, c.deletions), (3, 3));
}

#[test]
fn paths_in_order() {
    let c = parse_numstat(SAMPLE).unwrap();
    assert_eq!(c.paths, ["src/a.rs", "img.png", "vibecheck.toml"]);
    assert_eq!(c.files_changed, 3);
}

#[test]
fn root_config_only() {
    assert!(parse_numstat(SAMPLE).unwrap().config_changed);
    let c = parse_numstat(b"1\t0\tsub/vibecheck.toml\0").unwrap();
    assert!(!c.config_changed, "only the root config counts");
}

#[test]
fn empty_output() {
    assert_eq!(parse_numstat(b"").unwrap().files_changed, 0);
}

#[test]
fn bounded() {
    let mut many = Vec::new();
    for i in 0..=MAX_CHANGED_PATHS {
        many.extend_from_slice(format!("1\t0\tf{i}\0").as_bytes());
    }
    assert!(parse_numstat(&many).is_err());
    let long = format!("1\t0\t{}\0", "a".repeat(MAX_PATH_BYTES + 1));
    assert!(parse_numstat(long.as_bytes()).is_err());
    assert!(parse_numstat(b"1\t0\t\0").is_err());
}

fn paths(out: &[u8]) -> Vec<String> {
    parse_numstat(out).unwrap().paths
}

#[test]
fn trailing_nul_optional() {
    assert_eq!(parse_numstat(b"3\t1\ta.rs\x001\t2\tb.rs"), parse_numstat(b"3\t1\ta.rs\x001\t2\tb.rs\0"));
    assert_eq!(paths(b"1\t2\tb.rs"), ["b.rs"]);
}

#[test]
fn empty_records_skipped() {
    assert_eq!(parse_numstat(b"\0").unwrap().files_changed, 0);
    assert_eq!(paths(b"1\t2\ta\0\0\x003\t4\tb\0\0"), ["a", "b"]);
    assert_eq!(parse_numstat(b"\x001\t2\ta\0").unwrap().insertions, 1);
}

#[test]
fn record_shape() {
    assert_eq!(paths(b"1\t2\ta\tb.rs\0"), ["a\tb.rs"]);
    assert_eq!(paths(b"1\t2\t\tx\0"), ["\tx"]);
    assert!(parse_numstat(b"1\t2\0").is_err());
    assert!(parse_numstat(b"1 2 a.rs\0").is_err());
    assert!(parse_numstat(b"1\t2\ta.rs\x001\tb.rs\0").is_err());
}

#[test]
fn counts_are_digits_or_dash() {
    let c = parse_numstat(b"-\t4\ta\x005\t-\tb\x0003\t007\tc\0").unwrap();
    assert_eq!((c.insertions, c.deletions), (8, 11));
    for bad in ["+3", " 3", "3 ", "-1", "1.5", "", "a", "٣", "--", "0x1"] {
        let rec = format!("{bad}\t1\ta.rs\0");
        assert!(parse_numstat(rec.as_bytes()).is_err(), "insertions {bad:?}");
        let rec = format!("1\t{bad}\ta.rs\0");
        assert!(parse_numstat(rec.as_bytes()).is_err(), "deletions {bad:?}");
    }
}

#[test]
fn never_crashes_on_big_counts() {
    let max = u64::MAX;
    let c = parse_numstat(format!("{max}\t0\ta\0").as_bytes()).unwrap();
    assert_eq!(c.insertions, max);
    assert!(parse_numstat(b"18446744073709551616\t0\ta\0").is_err());
    assert!(parse_numstat(format!("{max}\t0\ta\x001\t0\tb\0").as_bytes()).is_err());
    assert!(parse_numstat(format!("0\t{max}\ta\x000\t1\tb\0").as_bytes()).is_err());
}

#[test]
fn not_utf8() {
    assert!(parse_numstat(b"1\t2\ta\xff.rs\0").is_err());
    assert!(parse_numstat(b"1\t2\ta.rs\0\xff").is_err());
}

#[test]
fn limits_are_inclusive() {
    let mut many = Vec::new();
    for i in 0..MAX_CHANGED_PATHS {
        many.extend_from_slice(format!("1\t0\tf{i}\0").as_bytes());
    }
    assert_eq!(parse_numstat(&many).unwrap().files_changed, MAX_CHANGED_PATHS as u64);
    let long = format!("1\t0\t{}\0", "a".repeat(MAX_PATH_BYTES));
    assert!(parse_numstat(long.as_bytes()).is_ok());
    let wide = format!("1\t0\t{}\0", "é".repeat(MAX_PATH_BYTES / 2 + 1));
    assert!(parse_numstat(wide.as_bytes()).is_err(), "the limit is in bytes, not characters");
}

#[test]
fn config_path_exact() {
    for other in ["./vibecheck.toml", "VIBECHECK.toml", "vibecheck.toml ", "vibecheck.tom", "x/vibecheck.toml"] {
        let rec = format!("1\t0\t{other}\0");
        assert!(!parse_numstat(rec.as_bytes()).unwrap().config_changed, "{other:?}");
    }
    assert!(parse_numstat(b"-\t-\tvibecheck.toml\0").unwrap().config_changed);
}
