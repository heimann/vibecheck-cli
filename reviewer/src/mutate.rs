//! Deliberate breaks ("mutants") of the lines a change added.
//!
//! Each mutant changes one small thing on one line: a comparison flipped, a
//! condition negated, a literal changed, a call deleted. A promise whose test
//! still passes with that break in place did not notice it. The operators are
//! textual and language-aware only as far as comments, strings, and test code;
//! they are a sample of simple edits, never every way the code could be wrong.

use crate::diff::{too_long, ChangedFile};
use crate::limits::MAX_CANDIDATES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Rust,
    Script,
    Elixir,
    Python,
    Go,
    Ruby,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mutant {
    pub file: String,
    /// 1-based line in the head version.
    pub line: u32,
    pub operator: &'static str,
    pub before: String,
    pub after: String,
}

/// What became of each changed file: mutants, or why none.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Candidates {
    pub mutants: Vec<Mutant>,
    /// Changed source files with added lines but no break the operators could make.
    pub unbreakable: Vec<String>,
    /// Changed files that are not source code the reviewer knows, or are tests.
    pub skipped: Vec<(String, String)>,
    pub truncated: bool,
}

pub fn lang_of(path: &str) -> Option<Lang> {
    let ext = path.rsplit_once('.').map(|(_, e)| e)?;
    Some(match ext {
        "rs" => Lang::Rust,
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => Lang::Script,
        "ex" => Lang::Elixir,
        "py" => Lang::Python,
        "go" => Lang::Go,
        "rb" => Lang::Ruby,
        _ => return None,
    })
}

/// Test code is what checks the promise, so breaking it says nothing.
pub fn is_test_path(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let dirs = path.split('/').rev().skip(1);
    dirs.into_iter()
        .any(|d| matches!(d, "test" | "tests" | "__tests__" | "spec" | "specs"))
        || name.contains(".test.")
        || name.contains(".spec.")
        || name.contains("_test.")
        || name.starts_with("test_")
        || name == "tests.rs"
        || name.ends_with("_spec.rb")
}

/// Every candidate mutant of every added line, in file and line order.
pub fn candidates(files: &[ChangedFile], heads: &dyn Fn(&str) -> Option<String>) -> Candidates {
    let mut out = Candidates::default();
    for file in files {
        if let Some(why) = &file.unreadable {
            out.skipped.push((file.path.clone(), why.clone()));
            continue;
        }
        if file.added.is_empty() {
            continue;
        }
        let Some(lang) = lang_of(&file.path) else {
            out.skipped
                .push((file.path.clone(), "not code the reviewer can break".into()));
            continue;
        };
        if is_test_path(&file.path) {
            out.skipped.push((file.path.clone(), "test code".into()));
            continue;
        }
        let head = heads(&file.path);
        let test_from = head
            .as_deref()
            .and_then(|text| test_region_start(lang, text));
        let docs = head
            .as_deref()
            .map(|text| doc_lines(lang, text))
            .unwrap_or_default();
        let before = out.mutants.len();
        for line in &file.added {
            let in_doc = docs.binary_search(&line.number).is_ok();
            if too_long(line) || in_doc || test_from.is_some_and(|t| line.number >= t) {
                continue;
            }
            for (operator, after) in line_mutants(lang, &line.text) {
                if out.mutants.len() == MAX_CANDIDATES {
                    out.truncated = true;
                    return out;
                }
                out.mutants.push(Mutant {
                    file: file.path.clone(),
                    line: line.number,
                    operator,
                    before: line.text.clone(),
                    after,
                });
            }
        }
        if out.mutants.len() == before {
            out.unbreakable.push(file.path.clone());
        }
    }
    out
}

/// Rust's inline tests: from the first `#[cfg(test)]` line to the end.
fn test_region_start(lang: Lang, text: &str) -> Option<u32> {
    if lang != Lang::Rust {
        return None;
    }
    let at = text.lines().position(|l| l.trim() == "#[cfg(test)]")?;
    u32::try_from(at + 1).ok()
}

/// Lines (1-based, sorted) of Elixir documentation heredocs, from the line
/// after `@moduledoc """`, `@doc """` or `@typedoc """` to the closing
/// quotes: prose no test can notice a change to. Only the documentation
/// attributes; any other heredoc may be data the code uses.
fn doc_lines(lang: Lang, text: &str) -> Vec<u32> {
    if lang != Lang::Elixir {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut close: Option<&str> = None;
    for (i, line) in text.lines().enumerate() {
        let t = line.trim();
        let number = u32::try_from(i + 1).unwrap_or(u32::MAX);
        if let Some(q) = close {
            out.push(number);
            if t.starts_with(q) {
                close = None;
            }
            continue;
        }
        let doc = ["@moduledoc ", "@doc ", "@typedoc "]
            .iter()
            .any(|a| t.starts_with(a));
        if doc {
            close = [r#"""""#, "'''"].into_iter().find(|q| t.ends_with(q));
        }
    }
    out
}

/// Picks at most `max` mutants spread over the change: files take turns,
/// and within a file every line's first mutant comes before any line's
/// second, so one large file cannot use up the whole budget. Deterministic.
pub fn sample(all: &[Mutant], max: usize) -> Vec<Mutant> {
    let mut files: Vec<Vec<&Mutant>> = Vec::new();
    for m in all {
        match files.iter_mut().find(|f| f[0].file == m.file) {
            Some(f) => f.push(m),
            None => files.push(vec![m]),
        }
    }
    let queues: Vec<Vec<&Mutant>> = files.iter().map(|f| by_line(f)).collect();
    let mut picked = Vec::new();
    let longest = queues.iter().map(Vec::len).max().unwrap_or(0);
    for round in 0..longest {
        for q in &queues {
            if picked.len() == max {
                return picked;
            }
            if let Some(m) = q.get(round) {
                picked.push((*m).clone());
            }
        }
    }
    picked
}

/// One file's mutants, each line's first before any line's second.
fn by_line<'a>(file: &[&'a Mutant]) -> Vec<&'a Mutant> {
    let mut lines: Vec<Vec<&Mutant>> = Vec::new();
    for m in file {
        match lines.last_mut() {
            Some(group) if group[0].line == m.line => group.push(m),
            _ => lines.push(vec![m]),
        }
    }
    let deepest = lines.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = Vec::new();
    for round in 0..deepest {
        out.extend(lines.iter().filter_map(|g| g.get(round).copied()));
    }
    out
}

fn comment_marker(lang: Lang) -> &'static str {
    match lang {
        Lang::Rust | Lang::Script | Lang::Go => "//",
        Lang::Elixir | Lang::Python | Lang::Ruby => "#",
    }
}

fn quotes(lang: Lang) -> &'static [char] {
    match lang {
        // `'` starts lifetimes and labels in Rust, so only `"` is a string there.
        Lang::Rust | Lang::Go => &['"'],
        Lang::Script => &['"', '\'', '`'],
        Lang::Elixir | Lang::Python | Lang::Ruby => &['"', '\''],
    }
}

/// Lines that only declare or import, where a textual break says nothing.
fn is_declaration(lang: Lang, code: &str) -> bool {
    const ANY: &[&str] = &["import ", "export * ", "*", "/*"];
    let own: &[&str] = match lang {
        Lang::Rust => &["use ", "#[", "#![", "mod ", "pub mod ", "pub use "],
        Lang::Script => &["export {", "type ", "export type ", "interface "],
        Lang::Elixir => &[
            "alias ",
            "require ",
            "use ",
            "@doc",
            "@moduledoc",
            // Marks a callback for the compiler's warnings; never runs.
            "@impl ",
            "@spec",
            "@type",
            "defmodule ",
        ],
        Lang::Python => &["from "],
        Lang::Go => &["package "],
        Lang::Ruby => &["require "],
    };
    ANY.iter().chain(own).any(|p| code.starts_with(p))
}

/// A span of the line: code, or a string literal with its quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    start: usize,
    end: usize,
    string: bool,
}

/// Splits the line into code and string spans, stopping at a line comment.
/// Returns `None` when a string is still open at the end (a multi-line string).
fn spans(lang: Lang, line: &str) -> Option<Vec<Span>> {
    let bytes = line.as_bytes();
    let marker = comment_marker(lang).as_bytes();
    let mut out = Vec::new();
    let (mut i, mut code_start) = (0, 0);
    while i < bytes.len() {
        let c = char::from(bytes[i]);
        if bytes[i..].starts_with(marker)
            && !(lang == Lang::Elixir && i > 0 && bytes[i - 1] == b'?')
        {
            break;
        }
        if quotes(lang).contains(&c) {
            let end = string_end(bytes, i)?;
            out.push(Span {
                start: code_start,
                end: i,
                string: false,
            });
            out.push(Span {
                start: i,
                end,
                string: true,
            });
            i = end;
            code_start = end;
            continue;
        }
        i += 1;
    }
    out.push(Span {
        start: code_start,
        end: i,
        string: false,
    });
    Some(out)
}

/// The index just past the closing quote of the string opened at `open`.
fn string_end(bytes: &[u8], open: usize) -> Option<usize> {
    let quote = bytes[open];
    let mut i = open + 1;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == quote {
            return Some(i + 1);
        }
        i += 1;
    }
    None
}

/// Every single-edit mutant of one line.
pub fn line_mutants(lang: Lang, line: &str) -> Vec<(&'static str, String)> {
    let trimmed = line.trim_start();
    if trimmed.is_empty() || is_declaration(lang, trimmed) {
        return Vec::new();
    }
    let Some(spans) = spans(lang, line) else {
        return Vec::new();
    };
    if trimmed.starts_with(comment_marker(lang)) {
        return Vec::new();
    }
    let mut out = branch_mutants(lang, line, &spans);
    for span in &spans {
        if span.string {
            string_mutant(line, *span, &mut out);
        } else {
            code_mutants(lang, line, *span, &mut out);
        }
    }
    if let Some(m) = delete_call(lang, line, &spans) {
        out.push(m);
    }
    out
}

/// Statement-level breaks: a condition forced to always or never hold (the
/// branch dropped or always taken), an Elixir pipeline step dropped, a
/// returned value replaced. They work on the line's code before any comment,
/// and only when the condition lies in code, not in a string.
fn branch_mutants(lang: Lang, line: &str, spans: &[Span]) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let code_end = spans.last().map_or(line.len(), |s| s.end);
    let code = &line[..code_end];
    let indent = line.len() - line.trim_start().len();
    if let Some((start, end)) = condition(lang, code, indent) {
        let in_string = spans
            .iter()
            .any(|s| s.string && s.start < end && s.end > start);
        if !in_string && end > start {
            let (never, always) = match lang {
                Lang::Python => ("False", "True"),
                _ => ("false", "true"),
            };
            out.push(("drop-branch", splice(line, start, end - start, never)));
            out.push(("force-branch", splice(line, start, end - start, always)));
        }
    }
    let trimmed = code.trim();
    if lang == Lang::Elixir && trimmed.starts_with("|> ") {
        out.push(("drop-pipe-step", line[..indent].to_string()));
    }
    if lang == Lang::Elixir {
        let mut steps = inline_pipe_steps(code, spans);
        for (open, close) in interpolations(line) {
            let inner = &line[..close];
            steps.extend(
                inline_pipe_steps(inner, &[])
                    .into_iter()
                    .filter(|(s, _)| *s > open),
            );
        }
        for (start, end) in steps {
            out.push(("drop-pipe-step", splice(line, start, end - start, "")));
        }
    }
    if chain_step(lang, trimmed) {
        out.push(("drop-chain-step", line[..indent].to_string()));
    }
    if let Some(m) = replace_return(lang, line, code, indent) {
        out.push(m);
    }
    jsx_condition(lang, line, code, spans, &mut out);
    out
}

/// Elixir `#{...}` interpolations on the line, as (just past `#{`, the
/// closing `}`). Their insides are code even in a string or a heredoc line,
/// which the line's spans read as a comment. None after a real comment.
fn interpolations(line: &str) -> Vec<(usize, usize)> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < b.len() {
        if b[i] == b'#' && b[i + 1] != b'{' && (i == 0 || b[i - 1] != b'?') && out.is_empty() {
            // A comment before any interpolation: nothing after it is code.
            if !line[..i].contains('"') {
                return out;
            }
        }
        if b[i] == b'#' && b[i + 1] == b'{' {
            let mut depth = 0usize;
            let close = (i + 1..b.len()).find(|&j| {
                match b[j] {
                    b'{' => depth += 1,
                    b'}' => depth = depth.saturating_sub(1),
                    _ => return false,
                }
                depth == 0
            });
            let Some(close) = close else {
                return out;
            };
            out.push((i + 2, close));
            i = close;
        }
        i += 1;
    }
    out
}

/// Byte ranges of each ` |> Step(...)` that follows other code on the line,
/// as in `job.args |> Map.keys() |> Enum.sort()`, with the step's call
/// closing on the same line and the pipe not inside a string.
fn inline_pipe_steps(code: &str, spans: &[Span]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let in_string = |at: usize| {
        spans
            .iter()
            .any(|s| s.string && s.start <= at && at < s.end)
    };
    let mut from = 0;
    while let Some(found) = code[from..].find(" |> ") {
        let start = from + found;
        from = start + 4;
        if code[..start].trim().is_empty() || in_string(start + 1) {
            continue;
        }
        let name_len = code[from..]
            .bytes()
            .take_while(|b| is_word_byte(*b) || *b == b'.')
            .count();
        let open = from + name_len;
        if name_len == 0 || code.as_bytes().get(open) != Some(&b'(') {
            continue;
        }
        if let Some(close) = matching_paren(code, open) {
            out.push((start, close + 1));
        }
    }
    out
}

/// A whole line that is one step of a method chain, such as
/// `.filter((s) => s.name)`, whose parentheses close on the same line.
fn chain_step(lang: Lang, trimmed: &str) -> bool {
    if !matches!(lang, Lang::Script | Lang::Rust) || !trimmed.starts_with('.') {
        return false;
    }
    let Some(open) = trimmed.find('(') else {
        return false;
    };
    let name_ok = trimmed[1..open].bytes().all(is_word_byte) && open > 1;
    name_ok && matching_paren(trimmed, open) == Some(trimmed.len() - 1)
}

/// Byte range of an `if`/`unless`/`while` condition on this line.
fn condition(lang: Lang, code: &str, indent: usize) -> Option<(usize, usize)> {
    let rest = &code[indent..];
    let rest_at = |prefix: &str| rest.strip_prefix(prefix).map(|_| indent + prefix.len());
    match lang {
        Lang::Script => {
            let open = ["if (", "} else if (", "else if (", "while ("]
                .iter()
                .find_map(|p| rest_at(p))?;
            let close = matching_paren(code, open - 1)?;
            Some((open, close))
        }
        Lang::Rust | Lang::Go => {
            if rest.starts_with("if let ") || rest.starts_with("} else if let ") {
                return None;
            }
            let start = ["if ", "} else if ", "else if ", "while "]
                .iter()
                .find_map(|p| rest_at(p))?;
            let end = code.trim_end().strip_suffix(" {")?.len();
            (end > start).then_some((start, end))
        }
        Lang::Elixir => {
            let start = ["if ", "unless "].iter().find_map(|p| rest_at(p))?;
            let end = code
                .trim_end()
                .strip_suffix(" do")
                .map(str::len)
                .or_else(|| code.find(", do:"))?;
            (end > start).then_some((start, end))
        }
        Lang::Python => {
            let start = ["if ", "elif ", "while "].iter().find_map(|p| rest_at(p))?;
            let end = code.trim_end().strip_suffix(':')?.len();
            (end > start).then_some((start, end))
        }
        Lang::Ruby => {
            let start = ["if ", "unless ", "elsif ", "while "]
                .iter()
                .find_map(|p| rest_at(p))?;
            Some((start, code.trim_end().len()))
        }
    }
}

/// The `)` that closes the `(` at `open`, on the same line.
fn matching_paren(code: &str, open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, b) in code.bytes().enumerate().skip(open) {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// `return x;` → `return null;` (TypeScript) or `return None` (Python).
fn replace_return(
    lang: Lang,
    line: &str,
    code: &str,
    indent: usize,
) -> Option<(&'static str, String)> {
    let rest = code[indent..].trim_end();
    let blank = match lang {
        Lang::Script => "null",
        Lang::Python => "None",
        _ => return None,
    };
    let value = rest.strip_prefix("return ")?;
    let value = value.strip_suffix(';').unwrap_or(value);
    let value = value.trim();
    // Already blank, or the start of a multi-line value such as `return (`.
    if value.is_empty() || ["null", "undefined", "None", "(", "[", "{"].contains(&value) {
        return None;
    }
    let semi = if lang == Lang::Script && rest.ends_with(';') {
        ";"
    } else {
        ""
    };
    Some((
        "return-value",
        format!(
            "{}return {blank}{semi}{}",
            &line[..indent],
            &line[code.len()..]
        ),
    ))
}

/// JSX `{cond && <X/>}`: the condition forced false, so the element never draws.
fn jsx_condition(
    lang: Lang,
    line: &str,
    code: &str,
    spans: &[Span],
    out: &mut Vec<(&'static str, String)>,
) {
    if lang != Lang::Script {
        return;
    }
    let trimmed = code.trim_start();
    let indent = code.len() - trimmed.len();
    let Some(and) = trimmed.find(" && ") else {
        return;
    };
    if !trimmed.starts_with('{') || and < 2 {
        return;
    }
    let (start, end) = (indent + 1, indent + and);
    if spans
        .iter()
        .any(|s| s.string && s.start < end && s.end > start)
    {
        return;
    }
    out.push(("drop-branch", splice(line, start, end - start, "false")));
}

fn string_mutant(line: &str, span: Span, out: &mut Vec<(&'static str, String)>) {
    let literal = &line[span.start..span.end];
    // Byte strings, raw prefixes and the like are left alone by being code.
    let replacement = if literal.len() == 2 {
        "\"vibecheck\""
    } else {
        "\"\""
    };
    let after = format!(
        "{}{}{}",
        &line[..span.start],
        replacement,
        &line[span.end..]
    );
    out.push(("string", after));
}

/// Operators that swap one token for another, each needing the token to
/// stand alone (spaces around symbols, word boundaries around words).
const SWAPS: &[(&str, &str, &str)] = &[
    (" === ", " !== ", "equality"),
    (" !== ", " === ", "equality"),
    (" == ", " != ", "equality"),
    (" != ", " == ", "equality"),
    (" < ", " >= ", "comparison"),
    (" <= ", " > ", "comparison"),
    (" > ", " <= ", "comparison"),
    (" >= ", " < ", "comparison"),
    (" && ", " || ", "logic"),
    (" || ", " && ", "logic"),
    (" + ", " - ", "arithmetic"),
    (" - ", " + ", "arithmetic"),
    (" * ", " / ", "arithmetic"),
    (" / ", " * ", "arithmetic"),
    // Off by one: the edge moves, the direction stays.
    (" < ", " <= ", "boundary"),
    (" <= ", " < ", "boundary"),
    (" > ", " >= ", "boundary"),
    (" >= ", " > ", "boundary"),
];

/// Library calls swapped for their opposite, per language. Each pattern
/// includes the call's opening parenthesis so it never matches a prefix.
fn call_swaps(lang: Lang) -> &'static [(&'static str, &'static str)] {
    match lang {
        Lang::Script => &[
            (".some(", ".every("),
            (".every(", ".some("),
            ("Math.min(", "Math.max("),
            ("Math.max(", "Math.min("),
            (".startsWith(", ".endsWith("),
            (".endsWith(", ".startsWith("),
            (".find(", ".findLast("),
        ],
        Lang::Elixir => &[
            ("Enum.filter(", "Enum.reject("),
            ("Enum.reject(", "Enum.filter("),
            ("Enum.any?(", "Enum.all?("),
            ("Enum.all?(", "Enum.any?("),
            ("Enum.min(", "Enum.max("),
            ("Enum.max(", "Enum.min("),
            ("Enum.take(", "Enum.drop("),
            ("Enum.drop(", "Enum.take("),
            ("String.starts_with?(", "String.ends_with?("),
            ("String.ends_with?(", "String.starts_with?("),
            ("{:ok, ", "{:error, "),
        ],
        Lang::Rust => &[
            (".any(", ".all("),
            (".all(", ".any("),
            (".min(", ".max("),
            (".max(", ".min("),
            (".starts_with(", ".ends_with("),
            (".ends_with(", ".starts_with("),
            (".take(", ".skip("),
            (".skip(", ".take("),
        ],
        Lang::Python => &[
            ("min(", "max("),
            ("max(", "min("),
            ("any(", "all("),
            ("all(", "any("),
        ],
        Lang::Go | Lang::Ruby => &[],
    }
}

const WORD_SWAPS: &[(&str, &str, &str)] = &[
    ("true", "false", "boolean"),
    ("false", "true", "boolean"),
    ("True", "False", "boolean"),
    ("False", "True", "boolean"),
    ("and", "or", "logic"),
    ("or", "and", "logic"),
];

fn code_mutants(lang: Lang, line: &str, span: Span, out: &mut Vec<(&'static str, String)>) {
    let code = &line[span.start..span.end];
    for (from, to, op) in SWAPS {
        for at in occurrences(code, from) {
            out.push((op, splice(line, span.start + at, from.len(), to)));
        }
    }
    for (from, to, op) in WORD_SWAPS {
        let words_ok = match *from {
            "and" | "or" => matches!(lang, Lang::Elixir | Lang::Python | Lang::Ruby),
            "True" | "False" => lang == Lang::Python,
            _ => lang != Lang::Python,
        };
        if words_ok {
            for at in word_occurrences(code, from) {
                out.push((op, splice(line, span.start + at, from.len(), to)));
            }
        }
    }
    for (from, to) in call_swaps(lang) {
        for at in occurrences(code, from) {
            let prev = at.checked_sub(1).map(|i| code.as_bytes()[i]);
            // `Enum.min(` must not match inside `MyEnum.min(`; `min(` must not match `xmin(`.
            if prev.is_some_and(|b| is_word_byte(b) && !from.starts_with('.')) {
                continue;
            }
            out.push(("call", splice(line, span.start + at, from.len(), to)));
        }
    }
    negations(lang, line, span, out);
    numbers(line, span, out);
}

fn occurrences(code: &str, pat: &str) -> Vec<usize> {
    code.match_indices(pat).map(|(i, _)| i).collect()
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn word_occurrences(code: &str, word: &str) -> Vec<usize> {
    let bytes = code.as_bytes();
    code.match_indices(word)
        .map(|(i, _)| i)
        .filter(|&i| {
            let before = i == 0
                || !(is_word_byte(bytes[i - 1]) || bytes[i - 1] == b'.' || bytes[i - 1] == b':');
            let after = i + word.len();
            before
                && (after == bytes.len() || !(is_word_byte(bytes[after]) || bytes[after] == b':'))
        })
        .collect()
}

fn splice(line: &str, at: usize, len: usize, with: &str) -> String {
    format!("{}{}{}", &line[..at], with, &line[at + len..])
}

/// `!x` → `x`, and `not x` → `x` where `not` is a word.
fn negations(lang: Lang, line: &str, span: Span, out: &mut Vec<(&'static str, String)>) {
    let code = &line.as_bytes()[span.start..span.end];
    for i in 0..code.len() {
        if code[i] != b'!' {
            continue;
        }
        let next = code.get(i + 1).copied().unwrap_or(b' ');
        let prev = if i == 0 { b' ' } else { code[i - 1] };
        let operand = is_word_byte(next) || next == b'(';
        // `println!(`, `x!=y`, `!=`: not a negation.
        if operand && !is_word_byte(prev) && prev != b')' && prev != b']' {
            out.push(("negation", splice(line, span.start + i, 1, "")));
        }
    }
    if matches!(lang, Lang::Elixir | Lang::Python | Lang::Ruby) {
        let code = &line[span.start..span.end];
        for at in word_occurrences(code, "not") {
            if code[at..].starts_with("not ") {
                out.push(("negation", splice(line, span.start + at, 4, "")));
            }
        }
    }
}

/// A whole decimal integer: 0 → 1, n → n + 1.
fn numbers(line: &str, span: Span, out: &mut Vec<(&'static str, String)>) {
    let code = &line.as_bytes()[span.start..span.end];
    let mut i = 0;
    while i < code.len() {
        if !code[i].is_ascii_digit()
            || (i > 0 && (is_word_byte(code[i - 1]) || code[i - 1] == b'.'))
        {
            i += 1;
            continue;
        }
        let mut end = i;
        while end < code.len() && code[end].is_ascii_digit() {
            end += 1;
        }
        let tail_ok = end == code.len() || !(is_word_byte(code[end]) || code[end] == b'.');
        let text = &line[span.start + i..span.start + end];
        if let (true, Ok(n)) = (tail_ok && text.len() <= 9, text.parse::<u64>()) {
            out.push((
                "number",
                splice(line, span.start + i, end - i, &(n + 1).to_string()),
            ));
            if n > 0 {
                out.push((
                    "number",
                    splice(line, span.start + i, end - i, &(n - 1).to_string()),
                ));
            }
        }
        i = end;
    }
}

/// A statement that is only a call, such as `send(x);`, deleted.
fn delete_call(lang: Lang, line: &str, spans: &[Span]) -> Option<(&'static str, String)> {
    if !matches!(lang, Lang::Rust | Lang::Script | Lang::Go) {
        return None;
    }
    let code_end = spans.last().map_or(line.len(), |s| s.end);
    let code = line[..code_end].trim();
    const KEEP: &[&str] = &[
        "let ", "const ", "var ", "return", "type ", "break", "continue",
    ];
    let is_call = code.ends_with(");") && code.contains('(') && !code.contains(" = ");
    if !is_call || KEEP.iter().any(|k| code.starts_with(k)) || code.starts_with('}') {
        return None;
    }
    let indent = &line[..line.len() - line.trim_start().len()];
    Some(("delete-call", indent.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::AddedLine;

    fn ops(lang: Lang, line: &str) -> Vec<(&'static str, String)> {
        line_mutants(lang, line)
    }

    #[test]
    fn comparisons_and_logic_flip_but_generics_and_arrows_do_not() {
        let m = ops(
            Lang::Rust,
            "    if a < b && v.len() >= 3 { go::<Vec<u8>>(x) }",
        );
        let afters: Vec<&str> = m.iter().map(|(_, a)| a.as_str()).collect();
        assert!(afters.contains(&"    if a >= b && v.len() >= 3 { go::<Vec<u8>>(x) }"));
        assert!(afters.contains(&"    if a < b || v.len() >= 3 { go::<Vec<u8>>(x) }"));
        assert!(afters.contains(&"    if a < b && v.len() < 3 { go::<Vec<u8>>(x) }"));
        assert!(afters.contains(&"    if a < b && v.len() >= 4 { go::<Vec<u8>>(x) }"));
        // `u8` is part of a word, so its 8 is not a number.
        assert!(!afters.iter().any(|a| a.contains("u9")));
        assert!(ops(Lang::Script, "const f = (a) => <div>{a}</div>;")
            .iter()
            .all(|(o, _)| *o != "comparison"));
    }

    #[test]
    fn strings_comments_and_declarations_are_handled() {
        let m = ops(Lang::Script, r#"  return `/c/${id}` + "x" // a < b"#);
        let afters: Vec<&str> = m.iter().map(|(_, a)| a.as_str()).collect();
        assert!(afters.contains(&r#"  return "" + "x" // a < b"#));
        assert!(afters.contains(&r#"  return `/c/${id}` + "" // a < b"#));
        assert!(afters.contains(&r#"  return `/c/${id}` - "x" // a < b"#));
        // Nothing inside the comment, nothing inside a string.
        assert!(!afters.iter().any(|a| a.contains(">=")));
        assert!(ops(Lang::Rust, "use std::fmt;").is_empty());
        assert!(ops(Lang::Rust, "    // if a < b").is_empty());
        assert!(ops(Lang::Elixir, "  alias Links.Repo").is_empty());
        // An unterminated string means a multi-line literal: leave the line alone.
        assert!(ops(Lang::Script, "  const s = \"open").is_empty());
    }

    #[test]
    fn negation_removal_skips_macros_and_not_equal() {
        let afters: Vec<String> = ops(Lang::Rust, "    if !ok && x != y { println!(\"{}\", z); }")
            .into_iter()
            .filter(|(o, _)| *o == "negation")
            .map(|(_, a)| a)
            .collect();
        assert_eq!(
            afters,
            vec!["    if ok && x != y { println!(\"{}\", z); }".to_string()]
        );
        let ex: Vec<String> = ops(Lang::Elixir, "    if not member?(x) and ok, do: 1")
            .into_iter()
            .map(|(_, a)| a)
            .collect();
        assert!(ex.contains(&"    if member?(x) and ok, do: 1".to_string()));
        assert!(ex.contains(&"    if not member?(x) or ok, do: 1".to_string()));
    }

    #[test]
    fn delete_call_keeps_bindings_and_returns() {
        assert_eq!(
            ops(Lang::Script, "  track(event);").last().unwrap(),
            &("delete-call", "  ".to_string())
        );
        assert!(ops(Lang::Script, "  const x = track(event);")
            .iter()
            .all(|(o, _)| *o != "delete-call"));
        assert!(ops(Lang::Rust, "    return go(x);")
            .iter()
            .all(|(o, _)| *o != "delete-call"));
    }

    #[test]
    fn test_paths_and_rust_test_modules_are_not_broken() {
        assert!(is_test_path("assets/js/inbox/test/row.test.tsx"));
        assert!(is_test_path("test/keepsake_web/live/inbox_test.exs"));
        assert!(is_test_path("crates/x/tests/cli.rs"));
        assert!(is_test_path("crates/x/src/sim/tests.rs"));
        assert!(!is_test_path("lib/keepsake/feeds.ex"));
        assert!(!is_test_path("src/attest.rs"));
        let file = ChangedFile {
            path: "src/a.rs".into(),
            added: vec![
                AddedLine {
                    number: 1,
                    text: "fn f() -> bool { true }".into(),
                },
                AddedLine {
                    number: 4,
                    text: "    assert!(true);".into(),
                },
            ],
            removed: 0,
            unreadable: None,
        };
        let head = "fn f() -> bool { true }\n\n#[cfg(test)]\nmod t {\n";
        let c = candidates(&[file], &|_| Some(head.to_string()));
        assert!(c.mutants.iter().all(|m| m.line == 1), "{:?}", c.mutants);
        assert!(!c.mutants.is_empty());
    }

    fn afters_of(lang: Lang, line: &str, op: &str) -> Vec<String> {
        ops(lang, line)
            .into_iter()
            .filter(|(o, _)| *o == op)
            .map(|(_, a)| a)
            .collect()
    }

    #[test]
    fn branches_are_dropped_and_forced_per_language() {
        assert_eq!(
            afters_of(
                Lang::Script,
                "  if (total >= 100 && !vip(x)) {",
                "drop-branch"
            ),
            vec!["  if (false) {".to_string()]
        );
        assert_eq!(
            afters_of(Lang::Script, "  if (a(b)) return c; // x", "force-branch"),
            vec!["  if (true) return c; // x".to_string()]
        );
        assert_eq!(
            afters_of(Lang::Rust, "    } else if n > 3 {", "drop-branch"),
            vec!["    } else if false {".to_string()]
        );
        assert!(afters_of(Lang::Rust, "    if let Some(x) = y {", "drop-branch").is_empty());
        assert_eq!(
            afters_of(Lang::Elixir, "    if user.admin? do", "drop-branch"),
            vec!["    if false do".to_string()]
        );
        assert_eq!(
            afters_of(
                Lang::Elixir,
                "    unless archived?(e), do: notify(e)",
                "force-branch"
            ),
            vec!["    unless true, do: notify(e)".to_string()]
        );
        assert_eq!(
            afters_of(Lang::Python, "    elif n < 0:", "drop-branch"),
            vec!["    elif False:".to_string()]
        );
        // A condition that is only a string is left to the string break.
        assert!(afters_of(Lang::Script, "  if (\"x\") {", "drop-branch").is_empty());
    }

    #[test]
    fn boundaries_move_by_one_in_both_directions() {
        let afters: Vec<String> = ops(Lang::Script, "  return n >= 10;")
            .into_iter()
            .map(|(_, a)| a)
            .collect();
        for want in [
            "  return n < 10;",
            "  return n > 10;",
            "  return n >= 11;",
            "  return n >= 9;",
            "  return null;",
        ] {
            assert!(
                afters.contains(&want.to_string()),
                "{want} not in {afters:?}"
            );
        }
        // 0 has no n - 1 break.
        assert!(!ops(Lang::Rust, "    x == 0")
            .iter()
            .any(|(_, a)| a.contains("-1")));
    }

    #[test]
    fn library_calls_and_pipelines_have_their_own_breaks() {
        assert_eq!(
            afters_of(Lang::Elixir, "    |> Enum.filter(&visible?/1)", "call"),
            vec!["    |> Enum.reject(&visible?/1)".to_string()]
        );
        assert_eq!(
            afters_of(
                Lang::Elixir,
                "    |> Enum.filter(&visible?/1)",
                "drop-pipe-step"
            ),
            vec!["    ".to_string()]
        );
        // Steps of a pipeline written on one line are dropped one at a time.
        assert_eq!(
            afters_of(
                Lang::Elixir,
                "    names = job.args |> Map.keys() |> Enum.sort()",
                "drop-pipe-step"
            ),
            vec![
                "    names = job.args |> Enum.sort()".to_string(),
                "    names = job.args |> Map.keys()".to_string(),
            ]
        );
        assert!(afters_of(Lang::Elixir, "    x = \"a |> b()\" <> y", "drop-pipe-step").is_empty());
        assert!(afters_of(Lang::Elixir, "    x |> then(fn y ->", "drop-pipe-step").is_empty());
        // Inside `#{...}`, in a string or a heredoc line, the pipe is code.
        assert_eq!(
            afters_of(
                Lang::Elixir,
                "    Arg keys: #{inspect(job.args |> Map.keys() |> Enum.sort())}",
                "drop-pipe-step"
            ),
            vec![
                "    Arg keys: #{inspect(job.args |> Enum.sort())}".to_string(),
                "    Arg keys: #{inspect(job.args |> Map.keys())}".to_string(),
            ]
        );
        assert!(afters_of(Lang::Elixir, "    # see #{a |> b()}", "drop-pipe-step").is_empty());
        assert_eq!(
            afters_of(Lang::Elixir, "    {:ok, entry}", "call"),
            vec!["    {:error, entry}".to_string()]
        );
        assert_eq!(
            afters_of(
                Lang::Script,
                "  const hit = xs.some((x) => x.id === id);",
                "call"
            ),
            vec!["  const hit = xs.every((x) => x.id === id);".to_string()]
        );
        // `Math.min(` swaps; a method of our own named `min` in TypeScript does not.
        assert!(afters_of(Lang::Script, "  const m = box.min(a);", "call").is_empty());
        assert!(afters_of(Lang::Python, "    return xmin(a)", "call").is_empty());
        assert_eq!(
            afters_of(Lang::Rust, "    v.iter().any(|x| *x)", "call"),
            vec!["    v.iter().all(|x| *x)".to_string()]
        );
    }

    #[test]
    fn jsx_conditions_and_returns() {
        assert_eq!(
            afters_of(Lang::Script, "              {stacks && (", "drop-branch"),
            vec!["              {false && (".to_string()]
        );
        assert!(afters_of(Lang::Script, "  return (", "return-value").is_empty());
        assert_eq!(
            afters_of(
                Lang::Script,
                "      .filter((s) => s.name)",
                "drop-chain-step"
            ),
            vec!["      ".to_string()]
        );
        // A step whose call continues on the next line is left alone.
        assert!(afters_of(Lang::Script, "      .map((s, i) => (", "drop-chain-step").is_empty());
        assert!(afters_of(Lang::Script, "  return null;", "return-value").is_empty());
        assert_eq!(
            afters_of(Lang::Python, "    return total - 10", "return-value"),
            vec!["    return None".to_string()]
        );
    }

    #[test]
    fn sample_spreads_over_files_then_lines() {
        let m = |file: &str, line, op| Mutant {
            file: file.into(),
            line,
            operator: op,
            before: String::new(),
            after: String::new(),
        };
        let all = vec![
            m("a.rs", 1, "a"),
            m("a.rs", 1, "b"),
            m("a.rs", 1, "c"),
            m("a.rs", 2, "a"),
            m("a.rs", 3, "a"),
            m("a.rs", 3, "b"),
            m("b.rs", 9, "a"),
            m("b.rs", 9, "b"),
        ];
        let picked: Vec<(String, u32, &str)> = sample(&all, 5)
            .iter()
            .map(|m| (m.file.clone(), m.line, m.operator))
            .collect();
        let want = vec![
            ("a.rs".to_string(), 1, "a"),
            ("b.rs".to_string(), 9, "a"),
            ("a.rs".to_string(), 2, "a"),
            ("b.rs".to_string(), 9, "b"),
            ("a.rs".to_string(), 3, "a"),
        ];
        assert_eq!(picked, want);
    }
}
