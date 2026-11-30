//! Parses `git diff -U0` into the lines a change added, by file and line number.

use crate::limits::{MAX_CHANGED_FILES, MAX_LINE_BYTES};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedLine {
    /// 1-based line number in the head version of the file.
    pub number: u32,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangedFile {
    pub path: String,
    pub added: Vec<AddedLine>,
    pub removed: u32,
    /// Binary, deleted, or a path git had to quote: present in the change but not probed.
    pub unreadable: Option<String>,
}

/// The command that produces what `parse` reads, run in the repo.
pub fn command(base: &str, head: &str) -> String {
    format!(
        "git -c core.quotePath=false diff -U0 --no-color --no-ext-diff --no-renames {base} {head} -- . ':(exclude).vibecheck'"
    )
}

pub fn parse(text: &str) -> Result<Vec<ChangedFile>, String> {
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut next_line: u32 = 0;
    let mut in_hunk = false;
    for raw in text.lines() {
        if raw.starts_with("diff --git ") {
            if files.len() == MAX_CHANGED_FILES {
                return Err(format!("more than {MAX_CHANGED_FILES} changed files"));
            }
            files.push(ChangedFile {
                path: path_from_header(raw),
                ..ChangedFile::default()
            });
            in_hunk = false;
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if let Some(hunk) = raw.strip_prefix("@@ ") {
            next_line = hunk_start(hunk)?;
            in_hunk = true;
        } else if !in_hunk {
            header_line(file, raw);
        } else if let Some(added) = raw.strip_prefix('+') {
            if next_line == 0 {
                return Err(format!("added line outside a hunk in {}", file.path));
            }
            file.added.push(AddedLine {
                number: next_line,
                text: added.to_string(),
            });
            next_line = next_line.saturating_add(1);
        } else if raw.starts_with('-') {
            file.removed = file.removed.saturating_add(1);
        }
    }
    for f in &mut files {
        if f.path.starts_with('"') || f.path.is_empty() {
            f.unreadable = Some("path git quotes".into());
        }
    }
    Ok(files)
}

fn header_line(file: &mut ChangedFile, raw: &str) {
    if let Some(rest) = raw.strip_prefix("+++ ") {
        match rest.strip_prefix("b/") {
            Some(p) if rest != "/dev/null" => file.path = p.to_string(),
            _ => file.unreadable = Some("deleted".into()),
        }
    } else if raw.starts_with("Binary files ") {
        file.unreadable = Some("binary".into());
    }
}

fn path_from_header(line: &str) -> String {
    // `diff --git a/p b/p`; the `+++` line overrides it when present.
    line.rsplit_once(" b/")
        .map(|(_, p)| p.to_string())
        .unwrap_or_default()
}

/// `-a,b +c,d @@ ...` → c. A pure deletion (`+c,0`) adds nothing.
fn hunk_start(hunk: &str) -> Result<u32, String> {
    let plus = hunk
        .split(' ')
        .find(|p| p.starts_with('+'))
        .ok_or_else(|| format!("hunk header without +: {hunk}"))?;
    let start = plus[1..].split(',').next().unwrap_or("");
    start
        .parse::<u32>()
        .map_err(|_| format!("bad hunk header: {hunk}"))
}

/// True if a line is too long to mutate safely (generated or minified code).
pub fn too_long(line: &AddedLine) -> bool {
    line.text.len() > MAX_LINE_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -3 +3,2 @@ fn x()
-    old
+    if a < b {
+        go();
@@ -10,0 +12 @@
+    tail();
diff --git a/gone.rs b/gone.rs
deleted file mode 100644
--- a/gone.rs
+++ /dev/null
@@ -1 +0,0 @@
-x
diff --git a/img.png b/img.png
Binary files a/img.png and b/img.png differ
";

    #[test]
    fn added_lines_carry_head_line_numbers() {
        let files = parse(DIFF).unwrap();
        assert_eq!(files.len(), 3);
        let a = &files[0];
        assert_eq!(a.path, "src/a.rs");
        let numbers: Vec<u32> = a.added.iter().map(|l| l.number).collect();
        assert_eq!(numbers, vec![3, 4, 12]);
        assert_eq!(a.added[0].text, "    if a < b {");
        assert_eq!(a.removed, 1);
        assert!(a.unreadable.is_none());
        assert_eq!(files[1].unreadable.as_deref(), Some("deleted"));
        assert_eq!(files[2].path, "img.png");
        assert_eq!(files[2].unreadable.as_deref(), Some("binary"));
    }

    #[test]
    fn header_lookalikes_inside_a_hunk_are_content() {
        // An added "++ b/x" shows as "+++ b/x"; a removed SQL comment as "--- c".
        let d = "diff --git a/c.sql b/c.sql\n--- a/c.sql\n+++ b/c.sql\n@@ -1 +1,2 @@\n--- c\n+++ b/x\n+ok\n";
        let files = parse(d).unwrap();
        assert_eq!(files[0].path, "c.sql");
        assert_eq!(files[0].removed, 1);
        let texts: Vec<&str> = files[0].added.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, vec!["++ b/x", "ok"]);
    }
}
