//! Reads the exact statement a Verus proof is about out of the crate's
//! source: each named function's signature with its `requires` and
//! `ensures`, plus every spec function, struct, enum, const and type alias
//! those mention, followed until nothing new turns up.
//!
//! This is what a person reads to decide whether the proof means what the
//! claim's sentence says, and what `[claim.proof] statement_sha256` pins.
//! Comments and indentation are left out, so rewording a comment or
//! reformatting does not change it; anything else does. A changed body of
//! an exec function does not change it either: that is what the proof is
//! for.
//!
//! It is a careful scanner, not a Rust parser. When it cannot find a
//! function it says so and the proof is not counted. Known blind spot: a
//! character literal holding a double quote (`'"'`) confuses its string
//! tracking, so the statement can come out wrong; the hash still changes,
//! so this can cause a false alarm but not a silent pass.

use std::collections::BTreeSet;

use vibecheck_core::digest::sha256_hex;

pub const MAX_SOURCE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_ITEMS: usize = 4096;
pub const MAX_STATEMENT_ITEMS: usize = 512;

/// One source file of the crate: its module path (`""` for the root) and text.
pub struct Source<'a> {
    pub path: &'a str,
    pub module: String,
    pub text: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Statement {
    pub text: String,
    pub sha256: String,
    /// `requires` clauses of the named functions: what callers outside the
    /// proof must make true, and nothing checks that they do.
    pub caller_obligations: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    ExecOrProofFn,
    SpecFn,
    Type,
}

#[derive(Debug, Clone)]
struct Item {
    name: String,
    qualified: String,
    kind: Kind,
    text: String,
}

/// The module path a file under `src/` contributes: `src/lib.rs` is the
/// root, `src/a/b.rs` and `src/a/b/mod.rs` are `a::b`.
pub fn module_of(rel_to_src: &str) -> Option<String> {
    let stem = rel_to_src.strip_suffix(".rs")?;
    if stem == "lib" {
        return Some(String::new());
    }
    let stem = stem.strip_suffix("/mod").unwrap_or(stem);
    Some(stem.replace('/', "::"))
}

pub fn extract(
    crate_name: &str,
    sources: &[Source],
    functions: &[String],
) -> Result<Statement, String> {
    let mut items = Vec::new();
    for s in sources {
        if s.text.len() > MAX_SOURCE_BYTES {
            return Err(format!("{} is over {MAX_SOURCE_BYTES} bytes", s.path));
        }
        let clean = strip_comments(s.text);
        let prefix = if s.module.is_empty() {
            crate_name.to_string()
        } else {
            format!("{crate_name}::{}", s.module)
        };
        scan_items(&clean, &prefix, &mut items)?;
    }
    let mut picked: Vec<usize> = Vec::new();
    let mut obligations = Vec::new();
    for f in functions {
        let found: Vec<usize> = (0..items.len())
            .filter(|&i| items[i].qualified == *f && items[i].kind == Kind::ExecOrProofFn)
            .collect();
        match found.as_slice() {
            [i] => {
                if has_word(&items[*i].text, "requires") {
                    obligations.push(format!(
                        "callers outside the proof meet the requires clause of {f}"
                    ));
                }
                picked.push(*i);
            }
            [] => {
                return Err(format!(
                    "no exec or proof function {f} inside verus! in the crate"
                ))
            }
            _ => return Err(format!("{f} is defined more than once")),
        }
    }
    render(&items, picked, obligations)
}

/// Follows every definition the picked functions mention, then writes the
/// statement: the functions in the order named, then definitions by name.
fn render(
    items: &[Item],
    mut picked: Vec<usize>,
    obligations: Vec<String>,
) -> Result<Statement, String> {
    let named = picked.len();
    let mut seen: BTreeSet<usize> = picked.iter().copied().collect();
    let mut next = 0;
    while next < picked.len() {
        if picked.len() > MAX_STATEMENT_ITEMS {
            return Err(format!(
                "the statement mentions more than {MAX_STATEMENT_ITEMS} definitions"
            ));
        }
        let words = identifiers(&items[picked[next]].text);
        // A method's `self` is its impl's type, which the text never names.
        let owner = items[picked[next]]
            .qualified
            .rsplit_once("::")
            .map(|(o, _)| o.to_string());
        for (i, item) in items.iter().enumerate() {
            let mentioned = words.contains(item.name.as_str())
                || (item.kind == Kind::Type && owner.as_deref() == Some(item.qualified.as_str()));
            if item.kind != Kind::ExecOrProofFn && mentioned && seen.insert(i) {
                picked.push(i);
            }
        }
        next += 1;
    }
    let mut defs: Vec<usize> = picked[named..].to_vec();
    defs.sort_by(|a, b| items[*a].qualified.cmp(&items[*b].qualified));
    let mut text = String::new();
    for i in picked[..named].iter() {
        text.push_str(&format!(
            "// proved: {}\n{}\n",
            items[*i].qualified, items[*i].text
        ));
    }
    for i in defs {
        text.push_str(&format!(
            "// relies on: {}\n{}\n",
            items[i].qualified, items[i].text
        ));
    }
    Ok(Statement {
        sha256: sha256_hex(text.as_bytes()),
        text,
        caller_obligations: obligations,
    })
}

/// Line ranges (1-based, inclusive) holding code outside every `verus!`
/// block, ignoring `use` lines and crate attributes. Verus checks none of it.
pub fn unchecked_lines(text: &str) -> Vec<(usize, usize)> {
    let clean = strip_comments(text);
    let bytes = clean.as_bytes();
    let blocks = verus_blocks(bytes);
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut offset = 0;
    for (n, line) in clean.split('\n').enumerate() {
        let start = offset;
        offset += line.len() + 1;
        let t = line.trim();
        if t.is_empty() || t.starts_with("use ") || t.starts_with("#![") {
            continue;
        }
        if blocks
            .iter()
            .any(|(a, b)| start <= *b && start + line.len() >= *a)
        {
            continue;
        }
        let lineno = n + 1;
        match out.last_mut() {
            Some((_, end)) if *end + 1 >= lineno.saturating_sub(1) => *end = lineno,
            _ => out.push((lineno, lineno)),
        }
    }
    out
}

/// Replaces `//` and `/* */` comments with nothing, keeping newlines and
/// string literals.
fn strip_comments(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            out.push(c);
            if c == b'\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 2;
                continue;
            }
            in_str = c != b'"';
            i += 1;
        } else if c == b'"' {
            in_str = true;
            out.push(c);
            i += 1;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                if b[i] == b'\n' {
                    out.push(b'\n');
                }
                i += 1;
            }
            i += 2;
        } else {
            out.push(c);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Byte ranges `[open, close]` of every `verus! { ... }` block.
fn verus_blocks(b: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(at) = find_word(b, i, "verus") {
        let mut j = at + 5;
        if b.get(j) != Some(&b'!') {
            i = j;
            continue;
        }
        j += 1;
        while j < b.len() && b[j].is_ascii_whitespace() {
            j += 1;
        }
        if b.get(j) == Some(&b'{') {
            if let Some(close) = matching(b, j) {
                out.push((j, close));
                i = close;
                continue;
            }
        }
        i = j;
    }
    out
}

/// The next occurrence of `word` as a whole identifier at or after `from`,
/// outside string literals.
fn find_word(b: &[u8], from: usize, word: &str) -> Option<usize> {
    let w = word.as_bytes();
    let mut i = from;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            in_str = c != b'"';
        } else if c == b'"' {
            in_str = true;
        } else if b[i..].starts_with(w)
            && (i == 0 || !is_ident(b[i - 1]))
            && b.get(i + w.len()).is_none_or(|n| !is_ident(*n))
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// The index of the bracket closing the one at `open`, skipping strings.
fn matching(b: &[u8], open: usize) -> Option<usize> {
    let mut depth: usize = 0;
    let mut i = open;
    let mut in_str = false;
    while i < b.len() {
        let c = b[i];
        if in_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            in_str = c != b'"';
        } else {
            match c {
                b'"' => in_str = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth = depth.checked_sub(1)?;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn line_start(b: &[u8], at: usize) -> usize {
    b[..at]
        .iter()
        .rposition(|c| *c == b'\n')
        .map_or(0, |p| p + 1)
}

/// Extends an item's start upward over attribute lines directly above it.
fn with_attributes(b: &[u8], start: usize) -> usize {
    let mut s = start;
    while s > 0 {
        let prev = line_start(b, s - 1);
        let line = String::from_utf8_lossy(&b[prev..s - 1]);
        if line.trim().starts_with("#[") {
            s = prev;
        } else {
            break;
        }
    }
    s
}

/// The type an `impl` block at `at` is for: the first identifier after
/// `for` if it has one, else after `impl` and its generics.
fn impl_target(b: &[u8], at: usize, open: usize) -> String {
    let header = String::from_utf8_lossy(&b[at + 4..open]).into_owned();
    let after = match header.split_once(" for ") {
        Some((_, t)) => t.to_string(),
        None => strip_generics(&header),
    };
    after
        .trim()
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .next()
        .unwrap_or_default()
        .to_string()
}

fn strip_generics(header: &str) -> String {
    let t = header.trim_start();
    if !t.starts_with('<') {
        return t.to_string();
    }
    let mut depth = 0usize;
    for (i, c) in t.char_indices() {
        match c {
            '<' => depth += 1,
            '>' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return t[i + 1..].to_string();
                }
            }
            _ => {}
        }
    }
    String::new()
}

fn scan_items(clean: &str, prefix: &str, items: &mut Vec<Item>) -> Result<(), String> {
    let b = clean.as_bytes();
    let blocks = verus_blocks(b);
    let mut impls: Vec<(usize, usize, String)> = Vec::new();
    for (open, close) in &blocks {
        let mut i = *open;
        while let Some(at) = find_word(b, i, "impl").filter(|a| a < close) {
            let brace = b[at..*close]
                .iter()
                .position(|c| *c == b'{')
                .map(|p| p + at);
            if let Some(brace) = brace {
                if let Some(end) = matching(b, brace) {
                    impls.push((brace, end, impl_target(b, at, brace)));
                }
            }
            i = at + 4;
        }
    }
    for (open, close) in &blocks {
        for kw in ["fn", "struct", "enum", "const", "type"] {
            let mut i = *open;
            while let Some(at) = find_word(b, i, kw).filter(|a| a < close) {
                i = at + kw.len();
                if items.len() == MAX_ITEMS {
                    return Err(format!("more than {MAX_ITEMS} items"));
                }
                if let Some(item) = item_at(b, at, kw, prefix, &impls)? {
                    items.push(item);
                }
            }
        }
    }
    Ok(())
}

fn item_at(
    b: &[u8],
    at: usize,
    kw: &str,
    prefix: &str,
    impls: &[(usize, usize, String)],
) -> Result<Option<Item>, String> {
    let mut j = at + kw.len();
    while j < b.len() && b[j].is_ascii_whitespace() {
        j += 1;
    }
    let name_end = (j..b.len()).find(|k| !is_ident(b[*k])).unwrap_or(b.len());
    if name_end == j {
        return Ok(None); // `fn(` in a type, `const {` blocks and the like
    }
    let name = String::from_utf8_lossy(&b[j..name_end]).into_owned();
    let start = line_start(b, at);
    let head = String::from_utf8_lossy(&b[start..at]).into_owned();
    if kw == "const" && head.contains("fn") {
        return Ok(None);
    }
    let kind = match kw {
        "fn" if has_word(&head, "spec") => Kind::SpecFn,
        "fn" => Kind::ExecOrProofFn,
        _ => Kind::Type,
    };
    let Some(end) = item_end(b, name_end, kind, kw) else {
        return Err(format!("cannot find where {name} ends"));
    };
    let owner = impls
        .iter()
        .filter(|(o, c, _)| *o < at && at < *c)
        .max_by_key(|(o, _, _)| *o)
        .map(|(_, _, t)| t.clone());
    let qualified = match owner {
        Some(t) => format!("{prefix}::{t}::{name}"),
        None => format!("{prefix}::{name}"),
    };
    let raw = String::from_utf8_lossy(&b[with_attributes(b, start)..end]).into_owned();
    Ok(Some(Item {
        name,
        qualified,
        kind,
        text: normalize(&raw),
    }))
}

/// Where an item's text ends (exclusive). An exec or proof function stops
/// before its body: the body is what the proof checks, not what it states.
fn item_end(b: &[u8], from: usize, kind: Kind, kw: &str) -> Option<usize> {
    let mut i = from;
    // Blocks owed to `if`, `else` and `match` inside a spec clause: those
    // braces are part of the clause, not the function's body.
    let mut owed: usize = 0;
    let mut specs = false;
    while i < b.len() {
        match b[i] {
            b'(' | b'[' => i = matching(b, i)?,
            b';' => return Some(i + 1),
            b'{' if kw == "fn" && specs && (owed > 0 || after_type_name(b, i)) => {
                owed = owed.saturating_sub(1);
                i = matching(b, i)?;
            }
            b'{' if kind == Kind::ExecOrProofFn => return Some(i),
            b'{' => return Some(matching(b, i)? + 1),
            c if is_ident(c) && (i == 0 || !is_ident(b[i - 1])) => {
                let end = (i..b.len()).find(|k| !is_ident(b[*k])).unwrap_or(b.len());
                let next = (end..b.len()).find(|k| !b[*k].is_ascii_whitespace());
                match &b[i..end] {
                    b"requires" | b"ensures" | b"recommends" | b"decreases" | b"returns" => {
                        specs = true;
                    }
                    b"if" | b"match" => owed += 1,
                    b"else" if next.is_some_and(|k| b[k] == b'{') => owed += 1,
                    _ => {}
                }
                i = end;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// A `{` right after a capitalised name on the same line opens a struct
/// literal. (A body's `{` sits on its own line once a function has specs.)
fn after_type_name(b: &[u8], brace: usize) -> bool {
    let mut j = brace;
    while j > 0 && b[j - 1].is_ascii_whitespace() && b[j - 1] != b'\n' {
        j -= 1;
    }
    let end = j;
    while j > 0 && is_ident(b[j - 1]) {
        j -= 1;
    }
    j < end && b[j].is_ascii_uppercase()
}

fn normalize(raw: &str) -> String {
    raw.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn has_word(text: &str, word: &str) -> bool {
    find_word(text.as_bytes(), 0, word).is_some()
}

fn identifiers(text: &str) -> BTreeSet<&str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = r#"
use vstd::prelude::*;
verus! {
/// A row. No name field.
#[derive(Clone, Copy)]
pub struct Row { pub band: u8, pub zip3: u32 }
pub struct Secret { pub name: u64 }
pub open spec fn band(y: u16) -> u8 { if y > 90 { 9u8 } else { (y / 10) as u8 } }
pub open spec fn unused() -> bool { true }
pub struct Store { rows: Vec<Row> }
impl Store {
    pub closed spec fn view(&self) -> Seq<Row> { self.rows@ }
    pub fn get(&self, y: u16) -> (r: Row)
        requires
            y < 200,
        ensures
            r.band == band(y), // the band rule
            match self.view().len() { 0 => true, _ => true },
    {
        Row { band: 0, zip3: 0 }
    }
}
fn helper(x: u8) -> (y: u8) ensures y == x { x }
} // verus!
impl Default for Store { fn default() -> Self { todo!() } }
"#;

    fn get() -> Statement {
        let src = [Source {
            path: "src/lib.rs",
            module: String::new(),
            text: SRC,
        }];
        extract("demo", &src, &["demo::Store::get".to_string()]).unwrap()
    }

    #[test]
    fn statement_holds_signature_specs_and_what_they_mention() {
        let s = get();
        assert!(s
            .text
            .starts_with("// proved: demo::Store::get\npub fn get(&self, y: u16) -> (r: Row)"));
        assert!(s.text.contains("r.band == band(y),"));
        assert!(!s.text.contains("the band rule"), "comments are left out");
        assert!(
            !s.text.contains("Row { band: 0"),
            "the exec body is not part of it"
        );
        for def in [
            "demo::Row\n",
            "demo::band\n",
            "demo::Store::view\n",
            "demo::Store\n",
        ] {
            assert!(
                s.text.contains(&format!("// relies on: {def}")),
                "missing {def}: {}",
                s.text
            );
        }
        assert!(!s.text.contains("unused") && !s.text.contains("Secret"));
        assert!(s.text.contains("#[derive(Clone, Copy)]\npub struct Row"));
        assert_eq!(s.caller_obligations.len(), 1);
    }

    #[test]
    fn what_changes_the_statement() {
        let base = get().sha256;
        let with = |from: &str, to: &str| {
            let text = SRC.replace(from, to);
            let src = [Source {
                path: "src/lib.rs",
                module: String::new(),
                text: &text,
            }];
            extract("demo", &src, &["demo::Store::get".to_string()])
                .unwrap()
                .sha256
        };
        assert_eq!(
            base,
            with("Row { band: 0, zip3: 0 }", "Row { band: 1, zip3: 2 }")
        );
        assert_eq!(base, with("// the band rule", "// reworded"));
        assert_eq!(base, with("        ensures", "    ensures"));
        assert_ne!(
            base,
            with("pub zip3: u32 }", "pub zip3: u32, pub name: u64 }")
        );
        assert_ne!(base, with("if y > 90", "if y > 89"));
        assert_ne!(
            base,
            with("r.band == band(y),", "r.band == band(y) || y == 7,")
        );
        assert_ne!(base, with("y < 200,", "y < 300,"));
    }

    #[test]
    fn missing_or_unproved_functions_are_errors() {
        let src = [Source {
            path: "src/lib.rs",
            module: String::new(),
            text: SRC,
        }];
        assert!(extract("demo", &src, &["demo::Store::nope".to_string()]).is_err());
        assert!(
            extract("demo", &src, &["demo::band".to_string()]).is_err(),
            "a spec fn proves nothing"
        );
        assert!(
            extract("demo", &src, &["demo::Store::default".to_string()]).is_err(),
            "outside verus!"
        );
        assert!(extract("demo", &src, &["demo::helper".to_string()]).is_ok());
    }

    #[test]
    fn finds_code_outside_verus() {
        assert_eq!(unchecked_lines(SRC), vec![(25, 25)]);
        assert_eq!(module_of("lib.rs").as_deref(), Some(""));
        assert_eq!(module_of("a/b/mod.rs").as_deref(), Some("a::b"));
    }
}
