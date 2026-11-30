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

/// One count field: `None` for git's binary marker `-`, else a decimal number.
fn parse_count(field: &[u8], record: usize) -> Result<Option<u64>, String> {
    if field == b"-" {
        return Ok(None);
    }
    if field.is_empty() || !field.iter().all(u8::is_ascii_digit) {
        return Err(format!(
            "numstat record {record}: bad count {:?}",
            String::from_utf8_lossy(field)
        ));
    }
    let text = std::str::from_utf8(field)
        .map_err(|_| format!("numstat record {record}: count is not ASCII"))?;
    text.parse::<u64>()
        .map(Some)
        .map_err(|_| format!("numstat record {record}: count {text} is too large"))
}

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
    let body = output
        .strip_suffix(b"\0")
        .ok_or_else(|| "numstat output does not end with NUL".to_string())?;

    for (record, line) in body.split(|&b| b == 0).enumerate() {
        if change.paths.len() >= MAX_CHANGED_PATHS {
            return Err(format!(
                "more than {MAX_CHANGED_PATHS} changed paths in numstat output"
            ));
        }
        let mut fields = line.splitn(3, |&b| b == b'\t');
        let (Some(ins), Some(del), Some(path)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(format!(
                "numstat record {record}: expected <insertions>\\t<deletions>\\t<path>"
            ));
        };
        let ins = parse_count(ins, record)?;
        let del = parse_count(del, record)?;
        let (ins, del) = match (ins, del) {
            (Some(i), Some(d)) => (i, d),
            (None, None) => (0, 0),
            _ => {
                return Err(format!(
                    "numstat record {record}: only one count is the binary marker '-'"
                ))
            }
        };
        if path.is_empty() {
            return Err(format!("numstat record {record}: empty path"));
        }
        if path.len() > MAX_PATH_BYTES {
            return Err(format!(
                "numstat record {record}: path is {} bytes, over the {MAX_PATH_BYTES} byte limit",
                path.len()
            ));
        }
        let path = std::str::from_utf8(path)
            .map_err(|_| format!("numstat record {record}: path is not UTF-8"))?;

        change.insertions = change
            .insertions
            .checked_add(ins)
            .ok_or_else(|| "total insertions overflow u64".to_string())?;
        change.deletions = change
            .deletions
            .checked_add(del)
            .ok_or_else(|| "total deletions overflow u64".to_string())?;
        if path == CONFIG_FILE {
            change.config_changed = true;
        }
        change.paths.push(path.to_string());
    }

    assert!(change.paths.len() <= MAX_CHANGED_PATHS);
    change.files_changed = change.paths.len() as u64;
    Ok(change)
}
