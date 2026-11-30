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

pub fn parse_numstat(output: &[u8]) -> Result<Change, String> {
    let text = std::str::from_utf8(output)
        .map_err(|e| format!("git numstat output is not valid UTF-8: {e}"))?;

    let mut change = Change {
        files_changed: 0,
        insertions: 0,
        deletions: 0,
        paths: Vec::new(),
        config_changed: false,
    };

    for record in text.split('\0').filter(|r| !r.is_empty()) {
        let mut fields = record.splitn(3, '\t');
        let (Some(ins), Some(del), Some(path)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(format!(
                "numstat record has fewer than two tabs: {record:?}"
            ));
        };
        let ins = parse_count(ins)?;
        let del = parse_count(del)?;

        if path.is_empty() {
            return Err("numstat record has an empty path".to_string());
        }
        if path.len() > MAX_PATH_BYTES {
            return Err(format!(
                "changed path is {} bytes, more than the limit of {MAX_PATH_BYTES}",
                path.len()
            ));
        }
        if change.paths.len() >= MAX_CHANGED_PATHS {
            return Err(format!("more than {MAX_CHANGED_PATHS} changed paths"));
        }

        change.insertions = change
            .insertions
            .checked_add(ins)
            .ok_or("total insertions overflow u64")?;
        change.deletions = change
            .deletions
            .checked_add(del)
            .ok_or("total deletions overflow u64")?;
        if path == CONFIG_FILE {
            change.config_changed = true;
        }
        change.paths.push(path.to_string());
    }

    change.files_changed = u64::try_from(change.paths.len())
        .map_err(|_| "changed path count does not fit in u64".to_string())?;
    Ok(change)
}

/// A count is `-` (binary file, counts as 0) or one or more ASCII digits.
fn parse_count(field: &str) -> Result<u64, String> {
    if field == "-" {
        return Ok(0);
    }
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("numstat count is not '-' or digits: {field:?}"));
    }
    field
        .parse::<u64>()
        .map_err(|_| format!("numstat count does not fit in u64: {field:?}"))
}
