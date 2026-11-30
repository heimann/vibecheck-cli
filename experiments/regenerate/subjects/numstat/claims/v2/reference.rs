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
        change.insertions = change
            .insertions
            .checked_add(parse_count(ins)?)
            .ok_or("git numstat insertions overflow u64")?;
        change.deletions = change
            .deletions
            .checked_add(parse_count(del)?)
            .ok_or("git numstat deletions overflow u64")?;
        change.config_changed |= path == CONFIG_FILE;
        change.paths.push(path.to_string());
    }
    change.files_changed = change.paths.len() as u64;
    Ok(change)
}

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
