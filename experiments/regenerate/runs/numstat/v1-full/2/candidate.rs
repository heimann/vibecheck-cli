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

/// Each record is `<added>\t<deleted>\t<path>\0`; binary files report `-`
/// for both counts. A final record without its NUL terminator is accepted.
pub fn parse_numstat(output: &[u8]) -> Result<Change, String> {
    let mut change = Change {
        files_changed: 0,
        insertions: 0,
        deletions: 0,
        paths: Vec::new(),
        config_changed: false,
    };
    let body = output.strip_suffix(b"\0").unwrap_or(output);
    if body.is_empty() {
        return Ok(change);
    }
    for record in body.split(|&b| b == 0) {
        if change.paths.len() >= MAX_CHANGED_PATHS {
            return Err(format!("more than {MAX_CHANGED_PATHS} changed paths"));
        }
        let (added, deleted, path) = split_record(record)?;
        if path.is_empty() {
            return Err("numstat record has an empty path".to_string());
        }
        if path.len() > MAX_PATH_BYTES {
            return Err(format!(
                "changed path is {} bytes, more than {MAX_PATH_BYTES}",
                path.len()
            ));
        }
        let path = std::str::from_utf8(path)
            .map_err(|_| "changed path is not valid UTF-8".to_string())?;
        match (added, deleted) {
            (b"-", b"-") => {}
            _ => {
                let added = parse_count(added)?;
                let deleted = parse_count(deleted)?;
                change.insertions = change
                    .insertions
                    .checked_add(added)
                    .ok_or("insertion count overflows u64")?;
                change.deletions = change
                    .deletions
                    .checked_add(deleted)
                    .ok_or("deletion count overflows u64")?;
            }
        }
        if path == CONFIG_FILE {
            change.config_changed = true;
        }
        change.paths.push(path.to_string());
    }
    change.files_changed =
        u64::try_from(change.paths.len()).map_err(|_| "path count does not fit u64")?;
    Ok(change)
}

fn split_record(record: &[u8]) -> Result<(&[u8], &[u8], &[u8]), String> {
    let mut parts = record.splitn(3, |&b| b == b'\t');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(a), Some(d), Some(p)) => Ok((a, d, p)),
        _ => Err(format!(
            "malformed numstat record: {:?}",
            String::from_utf8_lossy(record)
        )),
    }
}

fn parse_count(field: &[u8]) -> Result<u64, String> {
    if field.is_empty() || !field.iter().all(u8::is_ascii_digit) {
        return Err(format!(
            "bad numstat count: {:?}",
            String::from_utf8_lossy(field)
        ));
    }
    std::str::from_utf8(field)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("numstat count out of range: {:?}", String::from_utf8_lossy(field)))
}
