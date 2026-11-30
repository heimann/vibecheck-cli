//! A reader for the part of YAML that GitHub Actions workflows use: block
//! maps and lists, plain and quoted strings, `|` and `>` block text, and
//! one-line `[a, b]` and `{a: b}` lists and maps, and anchors (`&a`),
//! aliases (`*a`) and merge keys (`<<: *a`), which GitLab CI files lean on.
//! GitLab's `!reference [job, key]` is filled in once the file is read;
//! other tags are refused, so a file this cannot read is reported as
//! unread, never guessed at. No recursion: nodes live in one arena and refer
//! to each other by index.

use crate::limits::{MAX_ANCHORS, MAX_WORKFLOW_BYTES, MAX_YAML_NODES};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Node {
    Null,
    Str(String),
    Seq(Vec<usize>),
    Map(Vec<(String, usize)>),
    /// A `!reference` to something not in this file, such as a job in an
    /// included file, with the reason. Reads as nothing.
    Missing(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Doc {
    nodes: Vec<Node>,
}

pub const ROOT: usize = 0;

impl Doc {
    pub fn node(&self, id: usize) -> &Node {
        self.nodes.get(id).unwrap_or(&Node::Null)
    }

    /// The value under `key` when `id` is a map.
    pub fn get(&self, id: usize, key: &str) -> Option<usize> {
        match self.node(id) {
            Node::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| *v),
            _ => None,
        }
    }

    pub fn str(&self, id: usize) -> Option<&str> {
        match self.node(id) {
            Node::Str(s) => Some(s),
            _ => None,
        }
    }

    /// `key`'s string value.
    pub fn get_str(&self, id: usize, key: &str) -> Option<&str> {
        self.get(id, key).and_then(|v| self.str(v))
    }

    pub fn seq(&self, id: usize) -> &[usize] {
        match self.node(id) {
            Node::Seq(items) => items,
            _ => &[],
        }
    }

    pub fn map(&self, id: usize) -> &[(String, usize)] {
        match self.node(id) {
            Node::Map(entries) => entries,
            _ => &[],
        }
    }

    /// A string, or a list of strings, as a list.
    pub fn strings(&self, id: usize) -> Vec<String> {
        match self.node(id) {
            Node::Str(s) => vec![s.clone()],
            Node::Seq(items) => items
                .iter()
                .filter_map(|i| self.str(*i).map(str::to_string))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A map whose values are all strings, such as `env:` or `with:`.
    pub fn string_map(&self, id: usize) -> Vec<(String, String)> {
        self.map(id)
            .iter()
            .map(|(k, v)| (k.clone(), self.str(*v).unwrap_or("").to_string()))
            .collect()
    }

    /// Merges `other`, a file this one includes, as GitLab does: keys this
    /// file lacks come from `other`, maps both define merge key by key,
    /// and anything else this file defines wins (lists are replaced, not
    /// joined). No recursion: a worklist of map pairs.
    pub fn include(&mut self, other: Doc) -> Result<(), String> {
        let base = self.nodes.len();
        if base + other.nodes.len() > MAX_YAML_NODES {
            return Err(format!("more than {MAX_YAML_NODES} values"));
        }
        for n in other.nodes {
            self.nodes.push(match n {
                Node::Seq(v) => Node::Seq(v.into_iter().map(|i| i + base).collect()),
                Node::Map(e) => Node::Map(e.into_iter().map(|(k, v)| (k, v + base)).collect()),
                x => x,
            });
        }
        let mut work = vec![(ROOT, base)];
        while let Some((mine, theirs)) = work.pop() {
            for (k, v) in self.map(theirs).to_vec() {
                match self.get(mine, &k) {
                    None => {
                        if let Some(Node::Map(e)) = self.nodes.get_mut(mine) {
                            e.push((k, v));
                        }
                    }
                    Some(m)
                        if matches!(self.node(m), Node::Map(_))
                            && matches!(self.node(v), Node::Map(_)) =>
                    {
                        work.push((m, v));
                    }
                    Some(_) => {}
                }
            }
        }
        Ok(())
    }

    fn push(&mut self, n: Node) -> Result<usize, String> {
        if self.nodes.len() >= MAX_YAML_NODES {
            return Err(format!("more than {MAX_YAML_NODES} values"));
        }
        self.nodes.push(n);
        Ok(self.nodes.len() - 1)
    }

    fn add_item(&mut self, seq: usize, item: usize) {
        if let Some(Node::Seq(items)) = self.nodes.get_mut(seq) {
            items.push(item);
        }
    }

    fn add_entry(&mut self, map: usize, key: String, value: usize) -> Result<(), String> {
        if let Some(Node::Map(entries)) = self.nodes.get_mut(map) {
            if entries.iter().any(|(k, _)| *k == key) {
                return Err(format!("key {key:?} appears twice"));
            }
            entries.push((key, value));
        }
        Ok(())
    }

    fn remove_entry(&mut self, map: usize, key: &str) {
        if let Some(Node::Map(entries)) = self.nodes.get_mut(map) {
            entries.retain(|(k, _)| k != key);
        }
    }

    fn set(&mut self, id: usize, n: Node) {
        if let Some(slot) = self.nodes.get_mut(id) {
            *slot = n;
        }
    }
}

struct Frame {
    indent: usize,
    node: usize,
    seq: bool,
}

/// A key or list item whose value starts on a later line.
struct Pending {
    node: usize,
    /// The value must be indented more than this; `None` for the document.
    deeper_than: Option<usize>,
    /// A map key's list may sit at the key's own indent.
    seq_at_same: bool,
}

struct Parser<'a> {
    lines: Vec<&'a str>,
    at: usize,
    doc: Doc,
    stack: Vec<Frame>,
    pending: Option<Pending>,
    /// The last plain string, and its owner's indent, for continued lines.
    last_plain: Option<(usize, usize)>,
    /// Each anchor's name and the value it names; a later one wins.
    anchors: Vec<(String, usize)>,
    /// Map entries a merge key added, which the map's own keys replace.
    merged: Vec<(usize, String)>,
    /// Each `!reference` value and the path of keys it names.
    refs: Vec<(usize, Vec<String>)>,
}

/// `&name rest` as the name and the rest, for a value that starts with `&`.
fn anchor_of(v: &str) -> Option<(&str, &str)> {
    let v = v.strip_prefix('&')?;
    let end = v.find(' ').unwrap_or(v.len());
    Some((&v[..end], v[end..].trim_start()))
}

pub fn parse(src: &str) -> Result<Doc, String> {
    if src.len() as u64 > MAX_WORKFLOW_BYTES {
        return Err(format!("larger than {MAX_WORKFLOW_BYTES} bytes"));
    }
    let mut p = Parser {
        lines: src.lines().collect(),
        at: 0,
        doc: Doc {
            nodes: vec![Node::Null],
        },
        stack: Vec::new(),
        pending: Some(Pending {
            node: ROOT,
            deeper_than: None,
            seq_at_same: true,
        }),
        last_plain: None,
        anchors: Vec::new(),
        merged: Vec::new(),
        refs: Vec::new(),
    };
    while p.at < p.lines.len() {
        let no = p.at + 1;
        let raw = p.lines[p.at];
        p.at += 1;
        p.line(raw).map_err(|e| format!("line {no}: {e}"))?;
    }
    resolve_refs(&mut p.doc, p.refs)?;
    Ok(p.doc)
}

/// Fills in each `!reference` with a copy of what its path names. One
/// that names another is filled after it; passes are bounded, so a loop
/// is refused.
fn resolve_refs(doc: &mut Doc, mut pending: Vec<(usize, Vec<String>)>) -> Result<(), String> {
    for _ in 0..=pending.len() {
        if pending.is_empty() {
            return Ok(());
        }
        let waiting: Vec<usize> = pending.iter().map(|(id, _)| *id).collect();
        let mut left = Vec::new();
        for (id, path) in pending {
            let mut at = Some(ROOT);
            for k in &path {
                at = at.and_then(|n| doc.get(n, k));
            }
            match at {
                None => doc.set(
                    id,
                    Node::Missing(format!(
                        "!reference [{}] names nothing in this file (an included file, perhaps)",
                        path.join(", ")
                    )),
                ),
                Some(t) if waiting.contains(&t) => left.push((id, path)),
                Some(t) => {
                    let n = doc.node(t).clone();
                    doc.set(id, n);
                }
            }
        }
        pending = left;
    }
    Err("!reference values that name each other in a loop".into())
}

fn is_item(t: &str) -> bool {
    t == "-" || t.starts_with("- ")
}

impl Parser<'_> {
    fn line(&mut self, raw: &str) -> Result<(), String> {
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        let rest = &raw[indent..];
        if rest.starts_with('\t') {
            return Err("a tab in the indentation".into());
        }
        let body = strip_comment(rest);
        let body = body.trim_end();
        if body.is_empty() || (indent == 0 && body == "---") {
            return Ok(());
        }
        if indent == 0 && body == "..." {
            self.at = self.lines.len();
            return Ok(());
        }
        if let Some((id, owner)) = self.last_plain {
            if indent > owner && self.pending.is_none() {
                if let Node::Str(s) = self.doc.node(id).clone() {
                    self.doc.set(id, Node::Str(format!("{s} {}", body.trim())));
                }
                return Ok(());
            }
        }
        self.last_plain = None;
        self.structure(indent, body.to_string())
    }

    /// A line that is a map entry or list item, at `ind`.
    fn structure(&mut self, mut ind: usize, mut text: String) -> Result<(), String> {
        loop {
            self.resolve_pending(ind, &text)?;
            self.pop_to(ind, &text);
            let Some(top) = self.stack.last() else {
                return Err("text outside the document's map".into());
            };
            if ind > top.indent {
                return Err("unexpected indent".into());
            }
            let (top_node, top_seq) = (top.node, top.seq);
            if top_seq {
                let after = text[1..].trim_start_matches(' ');
                let col = ind + (text.len() - after.len());
                let item = self.doc.push(Node::Null)?;
                self.doc.add_item(top_node, item);
                let Some(after) = self.anchored(item, after)? else {
                    return Ok(());
                };
                if after.is_empty() {
                    self.pending = Some(Pending {
                        node: item,
                        deeper_than: Some(ind),
                        seq_at_same: false,
                    });
                    return Ok(());
                }
                if is_item(after) || split_key(after).is_some() {
                    self.pending = Some(Pending {
                        node: item,
                        deeper_than: Some(ind),
                        seq_at_same: false,
                    });
                    text = after.to_string();
                    ind = col;
                    continue;
                }
                return self.value(item, after, ind);
            }
            let Some((key, val)) = split_key(&text) else {
                return Err(format!("expected `key: value`, found {text:?}"));
            };
            if key == "<<" {
                return self.merge(top_node, &val);
            }
            if self.merged.iter().any(|(m, k)| *m == top_node && *k == key) {
                self.doc.remove_entry(top_node, &key);
                self.merged.retain(|(m, k)| !(*m == top_node && *k == key));
            }
            let child = self.doc.push(Node::Null)?;
            self.doc.add_entry(top_node, key, child)?;
            let Some(val) = self.anchored(child, &val)? else {
                return Ok(());
            };
            if val.is_empty() {
                self.pending = Some(Pending {
                    node: child,
                    deeper_than: Some(ind),
                    seq_at_same: true,
                });
                return Ok(());
            }
            return self.value(child, val, ind);
        }
    }

    /// `v` after naming any `&anchor` for `node`; `None` when `v` is an
    /// alias, which this fills `node` with.
    fn anchored<'v>(&mut self, node: usize, v: &'v str) -> Result<Option<&'v str>, String> {
        let v = match anchor_of(v) {
            Some((name, rest)) => {
                self.name_anchor(name, node)?;
                rest
            }
            None => v,
        };
        let Some(name) = v.strip_prefix('*') else {
            return Ok(Some(v));
        };
        let n = self.alias(name)?;
        self.doc.set(node, n);
        Ok(None)
    }

    fn name_anchor(&mut self, name: &str, node: usize) -> Result<(), String> {
        if name.is_empty() {
            return Err("an anchor with no name".into());
        }
        if self.anchors.len() >= MAX_ANCHORS {
            return Err(format!("more than {MAX_ANCHORS} anchors"));
        }
        self.anchors.push((name.to_string(), node));
        Ok(())
    }

    /// The value `*name` stands for. It shares the anchored value's
    /// children, which nothing changes once they are read.
    fn alias(&self, name: &str) -> Result<Node, String> {
        let name = name.trim();
        self.anchors
            .iter()
            .rev()
            .find(|(n, _)| n == name)
            .map(|(_, id)| self.doc.node(*id).clone())
            .ok_or_else(|| format!("the alias *{name} names no anchor before it"))
    }

    /// `<<: *a` or `<<: [*a, *b]`: the named maps' entries, under the
    /// map's own keys and earlier merges.
    fn merge(&mut self, map: usize, val: &str) -> Result<(), String> {
        let v = val.trim();
        let names: Vec<&str> = match v.strip_prefix('[').and_then(|x| x.strip_suffix(']')) {
            Some(list) => list.split(',').map(str::trim).collect(),
            None => vec![v],
        };
        for n in names {
            let name = n
                .strip_prefix('*')
                .ok_or_else(|| format!("a merge key takes aliases, found {n:?}"))?;
            let Node::Map(entries) = self.alias(name)? else {
                return Err(format!("the merge key's *{name} is not a map"));
            };
            for (k, child) in entries {
                if self.doc.get(map, &k).is_none() {
                    self.doc.add_entry(map, k.clone(), child)?;
                    self.merged.push((map, k));
                }
            }
        }
        Ok(())
    }

    fn resolve_pending(&mut self, ind: usize, text: &str) -> Result<(), String> {
        let Some(p) = self.pending.take() else {
            return Ok(());
        };
        let deeper = p.deeper_than.is_none_or(|d| ind > d);
        let same_seq = p.seq_at_same && p.deeper_than.is_some_and(|d| ind == d) && is_item(text);
        if !(deeper || same_seq) {
            return Ok(());
        }
        let seq = is_item(text);
        self.doc.set(
            p.node,
            if seq {
                Node::Seq(Vec::new())
            } else {
                Node::Map(Vec::new())
            },
        );
        self.stack.push(Frame {
            indent: ind,
            node: p.node,
            seq,
        });
        Ok(())
    }

    fn pop_to(&mut self, ind: usize, text: &str) {
        while let Some(top) = self.stack.last() {
            let ends_seq = top.seq && ind == top.indent && !is_item(text);
            if ind < top.indent || ends_seq {
                self.stack.pop();
            } else {
                break;
            }
        }
    }

    /// An inline value for `id`, whose key or dash sits at `owner`.
    fn value(&mut self, id: usize, v: &str, owner: usize) -> Result<(), String> {
        let first = v.chars().next().unwrap_or(' ');
        match first {
            '|' | '>' => {
                let text = self.block(v, owner)?;
                self.doc.set(id, Node::Str(text));
            }
            '[' => {
                let whole = self.flow_text(v, '[', ']')?;
                let mut items = Vec::new();
                for part in split_flow(&whole[1..whole.len() - 1])? {
                    let s = scalar(&part)?;
                    items.push(self.doc.push(Node::Str(s))?);
                }
                self.doc.set(id, Node::Seq(items));
            }
            '{' => {
                let whole = self.flow_text(v, '{', '}')?;
                self.doc.set(id, Node::Map(Vec::new()));
                for part in split_flow(&whole[1..whole.len() - 1])? {
                    let (k, val) = split_key(&part).ok_or_else(|| {
                        format!("expected `key: value` in {{...}}, found {part:?}")
                    })?;
                    let s = scalar(&val)?;
                    let child = self.doc.push(Node::Str(s))?;
                    self.doc.add_entry(id, k, child)?;
                }
            }
            '!' => {
                let Some(rest) = v.strip_prefix("!reference").map(str::trim_start) else {
                    return Err(format!("tags such as {v:?} are not supported"));
                };
                if !rest.starts_with('[') {
                    return Err(format!("expected !reference [..], found {v:?}"));
                }
                let whole = self.flow_text(rest, '[', ']')?;
                let mut path = Vec::new();
                for part in split_flow(&whole[1..whole.len() - 1])? {
                    path.push(scalar(&part)?);
                }
                if self.refs.len() >= MAX_ANCHORS {
                    return Err(format!("more than {MAX_ANCHORS} !reference values"));
                }
                self.refs.push((id, path));
            }
            '&' | '*' => {
                return Err("anchors and aliases inside other text are not supported".into())
            }
            '"' | '\'' => {
                let s = scalar(v)?;
                self.doc.set(id, Node::Str(s));
            }
            _ => {
                self.doc.set(id, Node::Str(v.to_string()));
                self.last_plain = Some((id, owner));
            }
        }
        Ok(())
    }

    /// A one-line `[..]` or `{..}`, joined with the lines after it until it closes.
    fn flow_text(&mut self, v: &str, open: char, close: char) -> Result<String, String> {
        let mut whole = v.trim().to_string();
        while depth(&whole, open, close) > 0 {
            let Some(next) = self.lines.get(self.at) else {
                return Err(format!("unclosed {open}"));
            };
            self.at += 1;
            whole.push(' ');
            whole.push_str(strip_comment(next).trim());
        }
        if depth(&whole, open, close) < 0 || !whole.ends_with(close) {
            return Err(format!("text after the closing {close}"));
        }
        if whole[1..whole.len() - 1].contains(['[', '{']) {
            return Err("nested [..] or {..} is not supported".into());
        }
        Ok(whole)
    }

    /// `|` and `>` text: the lines indented more than `owner`.
    fn block(&mut self, header: &str, owner: usize) -> Result<String, String> {
        let folded = header.starts_with('>');
        let opts = &header[1..];
        let chomp = if opts.contains('-') {
            '-'
        } else if opts.contains('+') {
            '+'
        } else {
            ' '
        };
        let explicit = opts.chars().find(char::is_ascii_digit);
        if opts.chars().any(|c| !matches!(c, '-' | '+' | '0'..='9')) {
            return Err(format!("unexpected text after {header:?}"));
        }
        let mut lines: Vec<String> = Vec::new();
        let mut width: Option<usize> = explicit
            .and_then(|d| d.to_digit(10))
            .map(|d| owner + d as usize);
        while let Some(raw) = self.lines.get(self.at) {
            let ind = raw.len() - raw.trim_start_matches(' ').len();
            if raw.trim().is_empty() {
                lines.push(String::new());
                self.at += 1;
                continue;
            }
            let w = *width.get_or_insert(ind);
            if ind < w || ind <= owner {
                break;
            }
            lines.push(raw[w..].to_string());
            self.at += 1;
        }
        let trailing = lines.iter().rev().take_while(|l| l.is_empty()).count();
        let kept = lines.len() - trailing;
        let body = &lines[..kept];
        let mut text = if folded { fold(body) } else { body.join("\n") };
        match chomp {
            '-' => {}
            '+' => {
                text.push('\n');
                text.push_str(&"\n".repeat(trailing));
            }
            _ => {
                if !body.is_empty() {
                    text.push('\n');
                }
            }
        }
        Ok(text)
    }
}

/// `>` text: lines join with a space, a blank line becomes a line break,
/// and more-indented lines stay as they are.
fn fold(lines: &[String]) -> String {
    let mut out = String::new();
    let mut prev_plain = false;
    for l in lines {
        let plain = !l.is_empty() && !l.starts_with(' ');
        if l.is_empty() {
            out.push('\n');
            prev_plain = false;
            continue;
        }
        if !out.is_empty() && !out.ends_with('\n') {
            out.push(if prev_plain && plain { ' ' } else { '\n' });
        }
        out.push_str(l);
        prev_plain = plain;
    }
    out
}

fn depth(s: &str, open: char, close: char) -> i64 {
    let mut d = 0i64;
    let mut quote: Option<char> = None;
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == open => d += 1,
            None if c == close => d -= 1,
            None => {}
        }
    }
    d
}

/// Items of a flow list or map, split at top-level commas.
fn split_flow(inner: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for c in inner.chars() {
        match quote {
            Some(q) if c == q => {
                quote = None;
                cur.push(c);
            }
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                cur.push(c);
            }
            None if c == ',' => {
                out.push(cur.trim().to_string());
                cur.clear();
            }
            None => cur.push(c),
        }
    }
    if quote.is_some() {
        return Err("unclosed quote".into());
    }
    if !cur.trim().is_empty() {
        out.push(cur.trim().to_string());
    }
    if out.iter().any(String::is_empty) {
        return Err("an empty item in a [..] list".into());
    }
    Ok(out)
}

/// One scalar: quoted, or plain.
fn scalar(v: &str) -> Result<String, String> {
    let v = v.trim();
    if let Some(inner) = v.strip_prefix('\'') {
        let Some(body) = inner.strip_suffix('\'') else {
            return Err(format!("unclosed quote in {v:?}"));
        };
        if body.replace("''", "").contains('\'') {
            return Err(format!("text after the closing quote in {v:?}"));
        }
        return Ok(body.replace("''", "'"));
    }
    if let Some(inner) = v.strip_prefix('"') {
        return unescape(inner).map_err(|e| format!("{e} in {v:?}"));
    }
    if v.starts_with(['&', '*', '!']) {
        return Err("anchors, aliases and tags are not supported".into());
    }
    Ok(v.to_string())
}

/// The inside of a double-quoted string, after the opening quote.
fn unescape(inner: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                return if chars.as_str().trim().is_empty() {
                    Ok(out)
                } else {
                    Err("text after the closing quote".into())
                };
            }
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('/') => out.push('/'),
                Some(' ') => out.push(' '),
                Some('0') => out.push('\0'),
                Some(o) => return Err(format!("unsupported escape \\{o}")),
                None => return Err("a lone backslash".into()),
            },
            _ => out.push(c),
        }
    }
    Err("unclosed quote".into())
}

/// `key: value` or `key:`; `None` when the text is not a map entry.
fn split_key(t: &str) -> Option<(String, String)> {
    if t.starts_with(['[', '{', '-']) && !t.starts_with("-:") {
        return None;
    }
    if let Some(q) = t.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let close = t[1..].find(q)? + 1;
        let after = &t[close + 1..];
        let val = after.strip_prefix(':')?;
        if !(val.is_empty() || val.starts_with(' ')) {
            return None;
        }
        let key = scalar(&t[..=close]).ok()?;
        return Some((key, val.trim().to_string()));
    }
    let at = match t.find(": ") {
        Some(i) => i,
        None if t.ends_with(':') => t.len() - 1,
        None => return None,
    };
    let key = t[..at].trim();
    if key.is_empty() {
        return None;
    }
    Some((key.to_string(), t[at + 1..].trim().to_string()))
}

/// The line without a `#` comment. A `#` starts one only at the start or
/// after a space, and only outside a quoted string that opens a value.
fn strip_comment(s: &str) -> &str {
    let b = s.as_bytes();
    let mut quote: Option<u8> = None;
    let mut prev_sig = b' ';
    let mut prev = b' ';
    for (i, &c) in b.iter().enumerate() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => {
                if (c == b'"' || c == b'\'')
                    && matches!(prev_sig, b':' | b'-' | b'[' | b',' | b'{' | b' ')
                    && (prev == b' ' || i == 0 || matches!(prev, b'[' | b'{' | b','))
                {
                    quote = Some(c);
                } else if c == b'#' && (i == 0 || prev == b' ') {
                    return &s[..i];
                }
            }
        }
        if c != b' ' {
            prev_sig = c;
        }
        prev = c;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_workflow_shape() {
        let src = "name: CI\non:\n  push:\n    branches: [main, 'rel/*']\n  pull_request:\n\
                   env:\n  A: 1 # one\n  B: \"x: #y\"\njobs:\n  test:\n    runs-on: ubuntu-latest\n\
                   \x20   steps:\n    - uses: actions/checkout@v4\n    - name: Run\n      run: |\n\
                   \x20       echo a\n\n        echo b # kept\n      env:\n        C: c\n\
                   \x20   - run: >-\n        one\n        two\n";
        let d = parse(src).unwrap();
        let on = d.get(ROOT, "on").unwrap();
        let push = d.get(on, "push").unwrap();
        assert_eq!(
            d.strings(d.get(push, "branches").unwrap()),
            ["main", "rel/*"]
        );
        assert_eq!(d.node(d.get(on, "pull_request").unwrap()), &Node::Null);
        let env = d.string_map(d.get(ROOT, "env").unwrap());
        assert_eq!(
            env,
            [("A".into(), "1".into()), ("B".into(), "x: #y".into())]
        );
        let job = d.get(d.get(ROOT, "jobs").unwrap(), "test").unwrap();
        let steps = d.seq(d.get(job, "steps").unwrap());
        assert_eq!(steps.len(), 3);
        assert_eq!(d.get_str(steps[0], "uses"), Some("actions/checkout@v4"));
        assert_eq!(
            d.get_str(steps[1], "run"),
            Some("echo a\n\necho b # kept\n")
        );
        assert_eq!(d.get_str(d.get(steps[1], "env").unwrap(), "C"), Some("c"));
        assert_eq!(d.get_str(steps[2], "run"), Some("one two"));
    }

    #[test]
    fn lists_at_the_keys_indent_and_nested_items() {
        let d = parse("steps:\n- run: a\n  name: n\n-\n  run: b\nm:\n  - - x\n").unwrap();
        let steps = d.seq(d.get(ROOT, "steps").unwrap());
        assert_eq!(d.get_str(steps[0], "name"), Some("n"));
        assert_eq!(d.get_str(steps[1], "run"), Some("b"));
        let m = d.seq(d.get(ROOT, "m").unwrap());
        assert_eq!(d.strings(m[0]), ["x"]);
    }

    #[test]
    fn refuses_what_it_cannot_read() {
        for bad in [
            "a: *x\n",
            "a: !secret x\n",
            "a:\n  <<: {b: 1}\n",
            "a: 1\na: 2\n",
            "a: [1, [2]]\n",
            "a: 'open\n",
            "a: 1\n  b: 2\n  c: 3\nd\n",
            "\ta: 1\n",
        ] {
            assert!(parse(bad).is_err(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn anchors_aliases_and_merge_keys() {
        let src = ".base: &base\n  image: ruby\n  script:\n    - one\nsetup: &setup\n  - bundle\n\
                   job:\n  <<: *base\n  image: node\n  before_script:\n    - *setup\n  tag: &t x\n  again: *t\n";
        let d = parse(src).unwrap();
        let job = d.get(ROOT, "job").unwrap();
        // The job's own key wins over the merged one, wherever it sits.
        assert_eq!(d.get_str(job, "image"), Some("node"));
        assert_eq!(d.strings(d.get(job, "script").unwrap()), ["one"]);
        let before = d.seq(d.get(job, "before_script").unwrap());
        assert_eq!(d.strings(before[0]), ["bundle"]);
        assert_eq!(d.get_str(job, "again"), Some("x"));
        assert_eq!(d.map(job).len(), 5);
    }

    #[test]
    fn gitlab_references_name_values_anywhere_in_the_file() {
        let src = "job:\n  script:\n    - !reference [.setup, script]\n    - make\n  vars: !reference [.vars]\n\
                   .setup:\n  script:\n    - one\n    - two\n.vars: !reference [.real]\n.real:\n  A: b\n";
        let d = parse(src).unwrap();
        let job = d.get(ROOT, "job").unwrap();
        let script = d.seq(d.get(job, "script").unwrap());
        assert_eq!(d.strings(script[0]), ["one", "two"]);
        assert_eq!(d.get_str(d.get(job, "vars").unwrap(), "A"), Some("b"));
        assert!(parse("a: !reference [b]\nb: !reference [a]\n").is_err());
        let dangling = parse("a: !reference [.elsewhere, script]\n").unwrap();
        assert!(matches!(
            dangling.node(dangling.get(ROOT, "a").unwrap()),
            Node::Missing(_)
        ));
    }

    #[test]
    fn folded_and_kept_text() {
        let d = parse("a: >\n  one\n  two\n\n  three\nb: |+\n  x\n\nc: |-\n  y\n").unwrap();
        assert_eq!(d.get_str(ROOT, "a"), Some("one two\nthree\n"));
        assert_eq!(d.get_str(ROOT, "b"), Some("x\n\n"));
        assert_eq!(d.get_str(ROOT, "c"), Some("y"));
    }

    #[test]
    fn multi_line_plain_text_and_quotes() {
        let d = parse("if: a ==\n  b\nq: 'it''s'\nk: \"t\\\"q\"\n'on': x\n").unwrap();
        assert_eq!(d.get_str(ROOT, "if"), Some("a == b"));
        assert_eq!(d.get_str(ROOT, "q"), Some("it's"));
        assert_eq!(d.get_str(ROOT, "k"), Some("t\"q"));
        assert_eq!(d.get_str(ROOT, "on"), Some("x"));
    }
}
