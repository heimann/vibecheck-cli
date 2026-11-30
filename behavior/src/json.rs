//! Canonical JSON, hashes, and the paths that name a part of an observation.
//!
//! Canonical JSON is the contract's: keys sorted bytewise, no whitespace,
//! integers only. `serde_json::Map` sorts its keys unless a crate in the build
//! turns on `preserve_order`; `canonical` sorts explicitly so that cannot
//! change what is hashed.

use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use crate::limits;

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest.iter() {
        out.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
        out.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
    }
    out
}

/// The canonical text of a value. Fails on floats, which the contract forbids
/// in records; observations keep floats as their decimal text instead (see
/// `from_untrusted`).
pub fn canonical(value: &Value) -> Result<String, String> {
    let sorted = sort_keys(value)?;
    serde_json::to_string(&sorted).map_err(|e| format!("cannot serialize JSON: {e}"))
}

pub fn canonical_sha256(value: &Value) -> Result<String, String> {
    Ok(sha256_hex(canonical(value)?.as_bytes()))
}

/// Copies `value` with every object's keys sorted and floats rejected,
/// walking with an explicit stack (no recursion).
fn sort_keys(value: &Value) -> Result<Value, String> {
    // Each frame is a source value and the slot path where its copy goes.
    enum Frame<'a> {
        Visit(&'a Value),
        BuildArray(usize),
        BuildObject(Vec<String>),
    }
    let mut stack = vec![Frame::Visit(value)];
    let mut built: Vec<Value> = Vec::new();
    let mut nodes = 0usize;
    while let Some(frame) = stack.pop() {
        nodes += 1;
        if nodes > limits::MAX_NODES * 4 {
            return Err("JSON value is too large".into());
        }
        match frame {
            Frame::Visit(Value::Array(items)) => {
                stack.push(Frame::BuildArray(items.len()));
                for item in items.iter().rev() {
                    stack.push(Frame::Visit(item));
                }
            }
            Frame::Visit(Value::Object(map)) => {
                let mut keys: Vec<&String> = map.keys().collect();
                keys.sort();
                stack.push(Frame::BuildObject(
                    keys.iter().map(|k| (*k).clone()).collect(),
                ));
                for key in keys.iter().rev() {
                    if let Some(child) = map.get(*key) {
                        stack.push(Frame::Visit(child));
                    }
                }
            }
            Frame::Visit(Value::Number(n)) if !(n.is_i64() || n.is_u64()) => {
                return Err(format!("floats are not allowed in canonical JSON: {n}"));
            }
            Frame::Visit(scalar) => built.push(scalar.clone()),
            Frame::BuildArray(len) => {
                let start = built.len() - len;
                let items = built.split_off(start);
                built.push(Value::Array(items));
            }
            Frame::BuildObject(keys) => {
                let start = built.len() - keys.len();
                let values = built.split_off(start);
                let mut map = Map::new();
                for (key, value) in keys.into_iter().zip(values) {
                    map.insert(key, value);
                }
                built.push(Value::Object(map));
            }
        }
    }
    built.pop().ok_or_else(|| "empty JSON value".to_string())
}

/// Turns JSON a harness printed into a value that canonicalizes: floats become
/// their decimal text, so `1.5` and `1.50` stay different only if the program
/// printed them differently.
pub fn from_untrusted(text: &str) -> Result<Value, String> {
    let mut out: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    let mut work: Vec<&mut Value> = vec![&mut out];
    let mut nodes = 0usize;
    while let Some(node) = work.pop() {
        nodes += 1;
        if nodes > limits::MAX_NODES * 4 {
            return Err("JSON value is too large".into());
        }
        let float_text = match &*node {
            Value::Number(n) if !(n.is_i64() || n.is_u64()) => Some(n.to_string()),
            _ => None,
        };
        if let Some(text) = float_text {
            *node = Value::String(text);
            continue;
        }
        match node {
            Value::Array(items) => work.extend(items.iter_mut()),
            Value::Object(map) => work.extend(map.values_mut()),
            _ => {}
        }
    }
    Ok(out)
}

/// One step into a JSON value.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Seg {
    Key(String),
    Index(usize),
}

impl Seg {
    fn text(&self) -> String {
        match self {
            Seg::Key(k) => k.clone(),
            Seg::Index(i) => i.to_string(),
        }
    }
}

/// Where in an observation a difference is, such as `stdout.3` or
/// `files."out/a.txt"`.
pub type ObsPath = Vec<Seg>;

pub fn path_text(path: &[Seg]) -> String {
    if path.is_empty() {
        return "(whole output)".into();
    }
    let mut out = String::new();
    for (i, seg) in path.iter().enumerate() {
        if i > 0 {
            out.push('.');
        }
        match seg {
            Seg::Index(n) => out.push_str(&n.to_string()),
            Seg::Key(k) if is_plain(k) => out.push_str(k),
            Seg::Key(k) => out.push_str(&Value::String(k.clone()).to_string()),
        }
    }
    out
}

fn is_plain(key: &str) -> bool {
    !key.is_empty()
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// A pattern over observation paths: segments separated by `.`; `*` inside a
/// segment matches any text, a whole `**` segment matches any number of
/// segments, and `"..."` is a literal segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathPattern {
    text: String,
    segs: Vec<PatSeg>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PatSeg {
    Any,
    Glob(String),
    Literal(String),
}

impl PathPattern {
    pub fn parse(text: &str) -> Result<PathPattern, String> {
        let bytes = text.as_bytes();
        let mut segs = Vec::new();
        let mut i = 0usize;
        if text.is_empty() {
            return Err("an empty path pattern matches nothing; use `**` for everything".into());
        }
        loop {
            if segs.len() >= limits::MAX_PATH_DEPTH {
                return Err(format!("path pattern `{text}` has too many segments"));
            }
            if bytes.get(i) == Some(&b'"') {
                let mut j = i + 1;
                let mut lit = String::new();
                loop {
                    match bytes.get(j) {
                        None => return Err(format!("unclosed quote in path pattern `{text}`")),
                        Some(b'"') => break,
                        Some(b'\\') => {
                            let next = bytes.get(j + 1).copied().ok_or_else(|| {
                                format!("dangling escape in path pattern `{text}`")
                            })?;
                            lit.push(char::from(next));
                            j += 2;
                        }
                        Some(_) => {
                            let ch = text[j..].chars().next().unwrap_or('?');
                            lit.push(ch);
                            j += ch.len_utf8();
                        }
                    }
                }
                segs.push(PatSeg::Literal(lit));
                i = j + 1;
            } else {
                let end = text[i..].find('.').map_or(text.len(), |p| i + p);
                let seg = &text[i..end];
                if seg.is_empty() {
                    return Err(format!("empty segment in path pattern `{text}`"));
                }
                segs.push(if seg == "**" {
                    PatSeg::Any
                } else {
                    PatSeg::Glob(seg.to_string())
                });
                i = end;
            }
            match bytes.get(i) {
                None => break,
                Some(b'.') => i += 1,
                Some(_) => return Err(format!("expected `.` in path pattern `{text}`")),
            }
        }
        Ok(PathPattern {
            text: text.to_string(),
            segs,
        })
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn matches(&self, path: &[Seg]) -> bool {
        let texts: Vec<String> = path.iter().map(Seg::text).collect();
        let pat: Vec<SegMatcher<'_>> = self
            .segs
            .iter()
            .map(|s| match s {
                PatSeg::Any => SegMatcher::Any,
                PatSeg::Glob(g) => SegMatcher::Glob(g),
                PatSeg::Literal(l) => SegMatcher::Literal(l),
            })
            .collect();
        segments_match(&pat, &texts)
    }
}

enum SegMatcher<'a> {
    Any,
    Glob(&'a str),
    Literal(&'a str),
}

/// Dynamic programming over pattern and path segments; no recursion.
fn segments_match(pat: &[SegMatcher<'_>], path: &[String]) -> bool {
    // ok[j] = pattern prefix of length i matches path prefix of length j.
    let mut ok = vec![false; path.len() + 1];
    ok[0] = true;
    for p in pat {
        let mut next = vec![false; path.len() + 1];
        match p {
            SegMatcher::Any => {
                let mut seen = false;
                for j in 0..=path.len() {
                    seen = seen || ok[j];
                    next[j] = seen;
                }
            }
            SegMatcher::Glob(g) => {
                for j in 1..=path.len() {
                    next[j] = ok[j - 1] && wildcard(g, &path[j - 1]);
                }
            }
            SegMatcher::Literal(l) => {
                for j in 1..=path.len() {
                    next[j] = ok[j - 1] && *l == path[j - 1];
                }
            }
        }
        ok = next;
    }
    ok[path.len()]
}

/// `*` matches any run of characters (including `/`); everything else is literal.
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Git pathspec glob matching, as `depends_on` uses: `*` and `?` stay inside
/// one directory, a `**` segment crosses any number, and a pattern also
/// matches everything under a directory it names.
pub fn pathspec_matches(pattern: &str, path: &str) -> bool {
    let pat: Vec<&str> = pattern.trim_end_matches('/').split('/').collect();
    let parts: Vec<String> = path.split('/').map(str::to_string).collect();
    let matchers: Vec<SegMatcher<'_>> = pat
        .iter()
        .map(|s| {
            if *s == "**" {
                SegMatcher::Any
            } else {
                SegMatcher::Glob(s)
            }
        })
        .collect();
    (1..=parts.len()).any(|n| segments_match_git(&matchers, &parts[..n]))
}

fn segments_match_git(pat: &[SegMatcher<'_>], path: &[String]) -> bool {
    let mut ok = vec![false; path.len() + 1];
    ok[0] = true;
    for p in pat {
        let mut next = vec![false; path.len() + 1];
        match p {
            SegMatcher::Any => {
                let mut seen = false;
                for j in 0..=path.len() {
                    seen = seen || ok[j];
                    next[j] = seen;
                }
            }
            SegMatcher::Glob(g) | SegMatcher::Literal(g) => {
                for j in 1..=path.len() {
                    next[j] = ok[j - 1] && git_segment(g, &path[j - 1]);
                }
            }
        }
        ok = next;
    }
    ok[path.len()]
}

fn git_segment(pattern: &str, text: &str) -> bool {
    if !pattern.contains('?') {
        return wildcard(pattern, text);
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Shortens a value's text for a report, saying how much was cut.
pub fn preview(text: &str) -> String {
    let count = text.chars().count();
    if count <= limits::REPORT_VALUE_CHARS {
        return text.to_string();
    }
    let kept: String = text.chars().take(limits::REPORT_VALUE_CHARS).collect();
    format!(
        "{kept}… ({} more characters)",
        count - limits::REPORT_VALUE_CHARS
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn p(segs: &[&str]) -> ObsPath {
        segs.iter()
            .map(|s| match s.parse::<usize>() {
                Ok(n) => Seg::Index(n),
                Err(_) => Seg::Key((*s).to_string()),
            })
            .collect()
    }

    #[test]
    fn canonical_sorts_nested_keys_and_rejects_floats() {
        let v = json!({"b": [{"z": 1, "a": 2}], "a": "x"});
        assert_eq!(canonical(&v).unwrap(), r#"{"a":"x","b":[{"a":2,"z":1}]}"#);
        assert!(canonical(&json!({"a": 1.5})).is_err());
        let untrusted = from_untrusted(r#"{"a": 1.50, "b": [2.0]}"#).unwrap();
        assert_eq!(canonical(&untrusted).unwrap(), r#"{"a":"1.5","b":["2.0"]}"#);
    }

    #[test]
    fn path_patterns_match_one_or_many_segments() {
        let star = PathPattern::parse("files.*").unwrap();
        assert!(star.matches(&p(&["files", "out/a.txt"])));
        assert!(!star.matches(&p(&["files"])));
        assert!(!star.matches(&p(&["files", "a", "b"])));
        let deep = PathPattern::parse("body.**.id").unwrap();
        assert!(deep.matches(&p(&["body", "id"])));
        assert!(deep.matches(&p(&["body", "0", "user", "id"])));
        assert!(!deep.matches(&p(&["body", "0", "user", "ids"])));
        let quoted = PathPattern::parse(r#"files."a.txt""#).unwrap();
        assert!(quoted.matches(&p(&["files", "a.txt"])));
        assert!(!quoted.matches(&p(&["files", "aXtxt"])));
        let glob = PathPattern::parse("headers.x-*").unwrap();
        assert!(glob.matches(&p(&["headers", "x-request-id"])));
        assert!(!glob.matches(&p(&["headers", "date"])));
        assert!(PathPattern::parse("a..b").is_err());
        assert!(PathPattern::parse("").is_err());
    }

    #[test]
    fn pathspec_globs_stay_inside_directories() {
        assert!(pathspec_matches("**", "a/b/c.rs"));
        assert!(pathspec_matches("src/*.rs", "src/a.rs"));
        assert!(!pathspec_matches("src/*.rs", "src/x/a.rs"));
        assert!(pathspec_matches("src/**/*.rs", "src/x/y/a.rs"));
        assert!(pathspec_matches("src", "src/x/a.rs"));
        assert!(!pathspec_matches("src", "srcs/a.rs"));
        assert!(pathspec_matches("a?.txt", "ab.txt"));
    }

    #[test]
    fn path_text_quotes_keys_that_need_it() {
        assert_eq!(
            path_text(&p(&["files", "out/a.txt", "3"])),
            r#"files."out/a.txt".3"#
        );
        assert_eq!(path_text(&[]), "(whole output)");
    }
}
