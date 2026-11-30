//! Parses `git diff --numstat -z --no-renames` into the bundle's `change` field.

pub const CONFIG_FILE: &str = "vibecheck.toml";
pub const MAX_CHANGED_PATHS: usize = 10_000;
pub const MAX_PATH_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub files_changed: u64,
    pub insertions: u64,
    pub deletions: u64,
    pub paths: Vec<String>,
    pub config_changed: bool,
}

fn parse_count(field: &str, what: &str, record: &str) -> Result<u64, String> {
    if field == "-" {
        return Ok(0);
    }
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("numstat: bad {what} count {field:?} in record {record:?}"));
    }
    field
        .parse::<u64>()
        .map_err(|_| format!("numstat: {what} count {field:?} does not fit in u64"))
}

pub fn parse_numstat(output: &[u8]) -> Result<Change, String> {
    let text = std::str::from_utf8(output)
        .map_err(|e| format!("numstat: output is not valid UTF-8: {e}"))?;

    let mut change = Change {
        files_changed: 0,
        insertions: 0,
        deletions: 0,
        paths: Vec::new(),
        config_changed: false,
    };

    for record in text.split('\0') {
        if record.is_empty() {
            continue;
        }
        let mut parts = record.splitn(3, '\t');
        let ins = parts.next();
        let del = parts.next();
        let path = parts.next();
        let (Some(ins), Some(del), Some(path)) = (ins, del, path) else {
            return Err(format!("numstat: record {record:?} has fewer than two tabs"));
        };
        let ins = parse_count(ins, "insertions", record)?;
        let del = parse_count(del, "deletions", record)?;
        if path.is_empty() {
            return Err(format!("numstat: empty path in record {record:?}"));
        }
        if path.len() > MAX_PATH_BYTES {
            return Err(format!(
                "numstat: path of {} bytes exceeds the limit of {MAX_PATH_BYTES}",
                path.len()
            ));
        }
        if change.paths.len() >= MAX_CHANGED_PATHS {
            return Err(format!(
                "numstat: more than {MAX_CHANGED_PATHS} changed paths"
            ));
        }
        change.insertions = change
            .insertions
            .checked_add(ins)
            .ok_or_else(|| "numstat: total insertions overflow u64".to_string())?;
        change.deletions = change
            .deletions
            .checked_add(del)
            .ok_or_else(|| "numstat: total deletions overflow u64".to_string())?;
        if path == CONFIG_FILE {
            change.config_changed = true;
        }
        change.paths.push(path.to_string());
    }

    change.files_changed = change.paths.len() as u64;
    Ok(change)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_and_binary() {
        let c = parse_numstat(b"1\t2\ta.rs\0-\t-\tbin.png\03\t4\tb.rs\0").unwrap();
        assert_eq!(c.insertions, 4);
        assert_eq!(c.deletions, 6);
        assert_eq!(c.paths, vec!["a.rs", "bin.png", "b.rs"]);
        assert_eq!(c.files_changed, 3);
        assert!(!c.config_changed);
    }

    #[test]
    fn empty_and_skips() {
        let e = parse_numstat(b"").unwrap();
        assert_eq!(e.files_changed, 0);
        assert!(e.paths.is_empty());
        assert_eq!(parse_numstat(b"\0").unwrap(), e);
        let a = parse_numstat(b"1\t1\tx\0\0").unwrap();
        assert_eq!(a, parse_numstat(b"1\t1\tx").unwrap());
        assert_eq!(a, parse_numstat(b"\0\x001\t1\tx\0").unwrap());
    }

    #[test]
    fn config() {
        assert!(parse_numstat(b"1\t0\tvibecheck.toml\0").unwrap().config_changed);
        for p in ["sub/vibecheck.toml", "./vibecheck.toml", "VIBECHECK.toml", "vibecheck.toml "] {
            let rec = format!("1\t0\t{p}\0");
            assert!(!parse_numstat(rec.as_bytes()).unwrap().config_changed, "{p}");
        }
    }

    #[test]
    fn shape_and_counts() {
        let c = parse_numstat(b"1\t2\ta\tb\0").unwrap();
        assert_eq!(c.paths, vec!["a\tb"]);
        assert!(parse_numstat(b"1\t2\0").is_err());
        assert!(parse_numstat(b"1 2 a\0").is_err());
        for bad in ["+3", " 3", "-1", "1.5", "", "--", "３"] {
            let rec = format!("{bad}\t0\tp\0");
            assert!(parse_numstat(rec.as_bytes()).is_err(), "{bad:?}");
            let rec = format!("0\t{bad}\tp\0");
            assert!(parse_numstat(rec.as_bytes()).is_err(), "{bad:?}");
        }
        assert!(parse_numstat(b"1\t1\t\0").is_err());
        assert!(parse_numstat(b"1\t1\ta\xff\0").is_err());
        assert!(parse_numstat(b"1\t1\ta\0\xff").is_err());
    }

    #[test]
    fn big_counts() {
        assert!(parse_numstat(b"18446744073709551616\t0\tp\0").is_err());
        let max = format!("{}\t{}\tp\0", u64::MAX, u64::MAX);
        assert!(parse_numstat(max.as_bytes()).is_ok());
        let two = format!("{m}\t0\tp\0{m}\t0\tq\0", m = u64::MAX);
        assert!(parse_numstat(two.as_bytes()).is_err());
        let two = format!("0\t{m}\tp\x001\t1\tq\0", m = u64::MAX);
        assert!(parse_numstat(two.as_bytes()).is_err());
    }

    #[test]
    fn limits() {
        let mut s = String::new();
        for i in 0..MAX_CHANGED_PATHS {
            s.push_str(&format!("1\t1\tf{i}\0"));
        }
        let c = parse_numstat(s.as_bytes()).unwrap();
        assert_eq!(c.files_changed, MAX_CHANGED_PATHS as u64);
        s.push_str("1\t1\textra\0");
        assert!(parse_numstat(s.as_bytes()).is_err());

        let p = "a".repeat(MAX_PATH_BYTES);
        assert!(parse_numstat(format!("1\t1\t{p}").as_bytes()).is_ok());
        let p = "a".repeat(MAX_PATH_BYTES + 1);
        assert!(parse_numstat(format!("1\t1\t{p}").as_bytes()).is_err());
    }
}
