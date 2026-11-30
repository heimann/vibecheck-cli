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

/// Parses one count: "-" (binary) is 0, otherwise one or more ASCII digits.
fn parse_count(field: &str, what: &str, record: usize) -> Result<u64, String> {
    if field == "-" {
        return Ok(0);
    }
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!(
            "numstat record {record}: {what} count {field:?} is not '-' or digits"
        ));
    }
    let mut value: u64 = 0;
    for b in field.bytes() {
        value = value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(b - b'0')))
            .ok_or_else(|| {
                format!("numstat record {record}: {what} count {field:?} does not fit in u64")
            })?;
    }
    Ok(value)
}

pub fn parse_numstat(output: &[u8]) -> Result<Change, String> {
    let text = std::str::from_utf8(output)
        .map_err(|e| format!("numstat output is not valid UTF-8: {e}"))?;

    let mut change = Change {
        files_changed: 0,
        insertions: 0,
        deletions: 0,
        paths: Vec::new(),
        config_changed: false,
    };

    for (index, record) in text.split('\0').enumerate() {
        if record.is_empty() {
            continue;
        }
        let mut fields = record.splitn(3, '\t');
        let (Some(ins), Some(del), Some(path)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(format!(
                "numstat record {index}: {record:?} does not have the shape <ins>\\t<del>\\t<path>"
            ));
        };
        let ins = parse_count(ins, "insertions", index)?;
        let del = parse_count(del, "deletions", index)?;
        if path.is_empty() {
            return Err(format!("numstat record {index}: empty path"));
        }
        if path.len() > MAX_PATH_BYTES {
            return Err(format!(
                "numstat record {index}: path is {} bytes, more than {MAX_PATH_BYTES}",
                path.len()
            ));
        }
        if change.paths.len() >= MAX_CHANGED_PATHS {
            return Err(format!(
                "numstat output lists more than {MAX_CHANGED_PATHS} changed paths"
            ));
        }
        change.insertions = change
            .insertions
            .checked_add(ins)
            .ok_or_else(|| "numstat total insertions overflow u64".to_string())?;
        change.deletions = change
            .deletions
            .checked_add(del)
            .ok_or_else(|| "numstat total deletions overflow u64".to_string())?;
        if path == CONFIG_FILE {
            change.config_changed = true;
        }
        change.paths.push(path.to_string());
    }

    change.files_changed = u64::try_from(change.paths.len())
        .map_err(|_| "numstat path count does not fit in u64".to_string())?;
    Ok(change)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_and_binary() {
        let c = parse_numstat(b"1\t2\ta.rs\0-\t-\tbin.png\03\t4\tb/c.rs\0").unwrap();
        assert_eq!(c.insertions, 4);
        assert_eq!(c.deletions, 6);
        assert_eq!(c.files_changed, 3);
        assert_eq!(c.paths, vec!["a.rs", "bin.png", "b/c.rs"]);
        assert!(!c.config_changed);
    }

    #[test]
    fn empty_and_skipped() {
        let c = parse_numstat(b"").unwrap();
        assert_eq!(c.files_changed, 0);
        assert!(c.paths.is_empty());
        assert_eq!(parse_numstat(b"\0").unwrap().files_changed, 0);
        let a = parse_numstat(b"1\t1\tx\0\0").unwrap();
        let b = parse_numstat(b"1\t1\tx").unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn config() {
        assert!(parse_numstat(b"1\t1\tvibecheck.toml").unwrap().config_changed);
        for p in ["sub/vibecheck.toml", "./vibecheck.toml", "VIBECHECK.toml", "vibecheck.toml "] {
            let rec = format!("1\t1\t{p}");
            assert!(!parse_numstat(rec.as_bytes()).unwrap().config_changed, "{p}");
        }
    }

    #[test]
    fn shape_and_counts() {
        let c = parse_numstat(b"1\t1\ta\tb").unwrap();
        assert_eq!(c.paths, vec!["a\tb"]);
        assert!(parse_numstat(b"1\tx").is_err());
        assert!(parse_numstat(b"1\t1\t").is_err());
        for bad in ["+3", " 3", "-1", "1.5", "", "--"] {
            let rec = format!("{bad}\t1\tp");
            assert!(parse_numstat(rec.as_bytes()).is_err(), "{bad:?}");
            let rec = format!("1\t{bad}\tp");
            assert!(parse_numstat(rec.as_bytes()).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn big_counts() {
        assert!(parse_numstat(b"18446744073709551616\t0\tp").is_err());
        assert!(parse_numstat(b"18446744073709551615\t0\tp").is_ok());
        assert!(parse_numstat(b"18446744073709551615\t0\tp\x001\t0\tq").is_err());
        assert!(parse_numstat(b"0\t18446744073709551615\tp\x000\t1\tq").is_err());
    }

    #[test]
    fn utf8() {
        assert!(parse_numstat(b"1\t1\t\xff").is_err());
        assert!(parse_numstat(b"1\t1\ta\0\xff").is_err());
    }

    #[test]
    fn limits() {
        let ok = "a".repeat(MAX_PATH_BYTES);
        assert!(parse_numstat(format!("1\t1\t{ok}").as_bytes()).is_ok());
        let long = "a".repeat(MAX_PATH_BYTES + 1);
        assert!(parse_numstat(format!("1\t1\t{long}").as_bytes()).is_err());

        let mut out = String::new();
        for i in 0..MAX_CHANGED_PATHS {
            out.push_str(&format!("1\t0\tf{i}\0"));
        }
        let c = parse_numstat(out.as_bytes()).unwrap();
        assert_eq!(c.files_changed, MAX_CHANGED_PATHS as u64);
        out.push_str("1\t0\textra\0");
        assert!(parse_numstat(out.as_bytes()).is_err());
    }
}
