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
            return Err(format!("numstat record {record:?} does not have two tabs"));
        };
        let ins = parse_count(ins, "insertions")?;
        let del = parse_count(del, "deletions")?;

        if path.is_empty() {
            return Err("numstat record has an empty path".to_string());
        }
        if path.len() > MAX_PATH_BYTES {
            return Err(format!(
                "path is {} bytes, more than the limit of {MAX_PATH_BYTES}",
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

    change.files_changed = change.paths.len() as u64;
    Ok(change)
}

/// A count is '-' (binary file, counts as 0) or one or more ASCII digits.
fn parse_count(field: &str, what: &str) -> Result<u64, String> {
    if field == "-" {
        return Ok(0);
    }
    if field.is_empty() || !field.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("{what} count {field:?} is not '-' or digits"));
    }
    field
        .parse::<u64>()
        .map_err(|_| format!("{what} count {field:?} does not fit in a u64"))
}
