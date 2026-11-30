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

/// Each record is `<added>\t<deleted>\t<path>\0`. A binary file reports `-`
/// for both counts. Anything malformed is an error rather than a guess.
pub fn parse_numstat(output: &[u8]) -> Result<Change, String> {
    let mut change = Change {
        files_changed: 0,
        insertions: 0,
        deletions: 0,
        paths: Vec::new(),
        config_changed: false,
    };
    if output.is_empty() {
        return Ok(change);
    }
    let Some(body) = output.strip_suffix(b"\0") else {
        return Err("numstat output does not end with NUL".to_string());
    };
    for (index, record) in body.split(|&b| b == 0).enumerate() {
        if change.paths.len() >= MAX_CHANGED_PATHS {
            return Err(format!(
                "more than {MAX_CHANGED_PATHS} changed paths in numstat output"
            ));
        }
        let mut fields = record.splitn(3, |&b| b == b'\t');
        let added = fields.next().unwrap_or_default();
        let (Some(deleted), Some(path)) = (fields.next(), fields.next()) else {
            return Err(format!(
                "numstat record {index} is not <added>\\t<deleted>\\t<path>"
            ));
        };
        let (added, deleted) = match (added, deleted) {
            (b"-", b"-") => (0, 0),
            _ => (parse_count(added, index)?, parse_count(deleted, index)?),
        };
        if path.is_empty() {
            return Err(format!("numstat record {index} has an empty path"));
        }
        if path.len() > MAX_PATH_BYTES {
            return Err(format!(
                "numstat record {index} has a path longer than {MAX_PATH_BYTES} bytes"
            ));
        }
        let path = std::str::from_utf8(path)
            .map_err(|_| format!("numstat record {index} has a path that is not UTF-8"))?;
        change.insertions = change
            .insertions
            .checked_add(added)
            .ok_or_else(|| "insertion count overflows u64".to_string())?;
        change.deletions = change
            .deletions
            .checked_add(deleted)
            .ok_or_else(|| "deletion count overflows u64".to_string())?;
        if path == CONFIG_FILE {
            change.config_changed = true;
        }
        change.paths.push(path.to_string());
    }
    change.files_changed = change.paths.len() as u64;
    Ok(change)
}

fn parse_count(field: &[u8], index: usize) -> Result<u64, String> {
    let bad = || {
        format!(
            "numstat record {index} has a bad line count {:?}",
            String::from_utf8_lossy(field)
        )
    };
    if field.is_empty() || !field.iter().all(u8::is_ascii_digit) {
        return Err(bad());
    }
    std::str::from_utf8(field)
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(bad)
}
