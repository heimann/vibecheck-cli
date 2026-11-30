//! Parses `git diff --numstat -z --no-renames` into the bundle's `change` field.

use crate::bundle::Change;
use crate::config::CONFIG_FILE;
use crate::limits::{MAX_CHANGED_PATHS, MAX_PATH_BYTES};

pub fn parse_numstat(output: &[u8]) -> Result<Change, String> {
    let text =
        std::str::from_utf8(output).map_err(|_| "git diff output is not UTF-8".to_string())?;
    let mut change = Change {
        files_changed: 0,
        insertions: 0,
        deletions: 0,
        paths: Vec::new(),
        config_changed: false,
    };
    for record in text.split('\0').filter(|r| !r.is_empty()) {
        if change.paths.len() == MAX_CHANGED_PATHS {
            return Err(format!(
                "change touches more than {MAX_CHANGED_PATHS} paths"
            ));
        }
        let mut fields = record.splitn(3, '\t');
        let (Some(ins), Some(del), Some(path)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(format!("unexpected git numstat record {record:?}"));
        };
        if path.is_empty() || path.len() > MAX_PATH_BYTES {
            return Err(format!(
                "changed path is empty or longer than {MAX_PATH_BYTES} bytes"
            ));
        }
        // Binary files report "-" for both counts.
        change.insertions = add_count(change.insertions, ins)?;
        change.deletions = add_count(change.deletions, del)?;
        change.config_changed |= path == CONFIG_FILE;
        change.paths.push(path.to_string());
    }
    change.files_changed = change.paths.len() as u64;
    Ok(change)
}

/// Adds one count to a running total. A total past u64::MAX is an error,
/// never a crash (claim numstat-counts-never-overflow).
fn add_count(total: u64, field: &str) -> Result<u64, String> {
    total
        .checked_add(parse_count(field)?)
        .ok_or_else(|| "git numstat counts add up to more than u64::MAX".to_string())
}

/// Plain ASCII digits, or "-" for a binary file. Rust's `u64::from_str`
/// also accepts a leading '+', which git never prints (claim
/// numstat-counts-are-digits).
fn parse_count(field: &str) -> Result<u64, String> {
    if field == "-" {
        return Ok(0);
    }
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("unexpected git numstat count {field:?}"));
    }
    field
        .parse()
        .map_err(|_| format!("unexpected git numstat count {field:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_binary_and_config_changes() {
        let out = b"3\t1\tsrc/a.rs\0-\t-\timg.png\x000\t2\tvibecheck.toml\0";
        let c = parse_numstat(out).unwrap();
        assert_eq!((c.files_changed, c.insertions, c.deletions), (3, 3, 3));
        assert_eq!(c.paths, ["src/a.rs", "img.png", "vibecheck.toml"]);
        assert!(c.config_changed);
        let c = parse_numstat(b"1\t0\tsub/vibecheck.toml\0").unwrap();
        assert!(!c.config_changed, "only the root config counts");
        assert_eq!(parse_numstat(b"").unwrap().files_changed, 0);
    }
}
