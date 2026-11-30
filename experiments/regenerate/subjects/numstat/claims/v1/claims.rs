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
