//! Normalizing observations, finding where two differ, and telling noise from
//! behavior.
//!
//! Noise is found, not assumed: each version runs every input more than once.
//! A path whose value changes between runs of the same version is unstable,
//! and a difference at, inside, or around an unstable path is reported as
//! "can't tell", never as "same" and never as a finding. Normalizers in
//! `behavior.toml` can make known noise (clocks, ids, ordering) stable, and
//! each one is listed in the report with its reason.

use serde_json::Value;

use crate::config::{Action, MaskKind, Rule};
use crate::json::{self, ObsPath, Seg};
use crate::limits;

/// Applies the normalizers. Returns the paths that were ignored, so the
/// report can say what was not compared.
pub fn normalize(value: &mut Value, rules: &[Rule]) -> Result<Vec<ObsPath>, String> {
    let mut ignored = Vec::new();
    let mut to_sort: Vec<ObsPath> = Vec::new();
    let mut stack: Vec<(ObsPath, &mut Value)> = vec![(Vec::new(), &mut *value)];
    let mut nodes = 0usize;
    while let Some((path, node)) = stack.pop() {
        nodes += 1;
        if nodes > limits::MAX_NODES || path.len() > limits::MAX_PATH_DEPTH {
            return Err("observation is too large or too deep to compare".into());
        }
        let here: Vec<&Rule> = rules.iter().filter(|r| r.pattern.matches(&path)).collect();
        if let Value::String(s) = node {
            for rule in here.iter().filter(|r| r.action == Action::Mask) {
                *s = mask(s, &rule.masks);
            }
        }
        if node.is_array() && here.iter().any(|r| r.action == Action::Sort) {
            to_sort.push(path.clone());
        }
        match node {
            Value::Object(map) => {
                let keys: Vec<String> = map.keys().cloned().collect();
                for key in keys {
                    let mut child = path.clone();
                    child.push(Seg::Key(key.clone()));
                    if is_ignored(rules, &child) {
                        map.remove(&key);
                        ignored.push(child);
                    }
                }
                for (key, child) in map.iter_mut() {
                    let mut p = path.clone();
                    p.push(Seg::Key(key.clone()));
                    stack.push((p, child));
                }
            }
            Value::Array(items) => {
                let mut kept = Vec::with_capacity(items.len());
                for (i, item) in std::mem::take(items).into_iter().enumerate() {
                    let mut child = path.clone();
                    child.push(Seg::Index(i));
                    if is_ignored(rules, &child) {
                        ignored.push(child);
                    } else {
                        kept.push(item);
                    }
                }
                *items = kept;
                for (i, child) in items.iter_mut().enumerate() {
                    let mut p = path.clone();
                    p.push(Seg::Index(i));
                    stack.push((p, child));
                }
            }
            _ => {}
        }
    }
    sort_arrays(value, &to_sort)?;
    Ok(ignored)
}

fn is_ignored(rules: &[Rule], path: &[Seg]) -> bool {
    rules
        .iter()
        .any(|r| r.action == Action::Ignore && r.pattern.matches(path))
}

fn sort_arrays(root: &mut Value, paths: &[ObsPath]) -> Result<(), String> {
    // Deepest first, so an inner array is in order before its parent is sorted.
    for path in paths.iter().rev() {
        let mut node = &mut *root;
        for seg in path {
            node = match (seg, node) {
                (Seg::Key(k), Value::Object(m)) => {
                    m.get_mut(k).ok_or("path vanished while sorting")?
                }
                (Seg::Index(i), Value::Array(a)) => {
                    a.get_mut(*i).ok_or("path vanished while sorting")?
                }
                _ => return Err("path vanished while sorting".into()),
            };
        }
        if let Value::Array(items) = node {
            let mut keyed: Vec<(String, Value)> = Vec::with_capacity(items.len());
            for item in std::mem::take(items) {
                keyed.push((json::canonical(&item)?, item));
            }
            keyed.sort_by(|a, b| a.0.cmp(&b.0));
            *items = keyed.into_iter().map(|(_, v)| v).collect();
        }
    }
    Ok(())
}

/// Replaces each run that looks like one of `kinds` with `<kind>`.
pub fn mask(text: &str, kinds: &[MaskKind]) -> String {
    let mut out = text.to_string();
    for kind in kinds {
        out = mask_one(&out, *kind);
    }
    out
}

fn mask_one(text: &str, kind: MaskKind) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < chars.len() {
        let boundary = i == 0 || !chars[i - 1].is_ascii_alphanumeric();
        let len = if boundary {
            match_at(&chars[i..], kind)
        } else {
            0
        };
        let ends_clean = chars
            .get(i + len)
            .is_none_or(|c| !c.is_ascii_alphanumeric() || kind == MaskKind::Timestamp);
        if len > 0 && ends_clean {
            out.push_str(match kind {
                MaskKind::Timestamp => "<timestamp>",
                MaskKind::Uuid => "<uuid>",
                MaskKind::Hex => "<hex>",
                MaskKind::Base64 => "<base64>",
                MaskKind::Digits => "<digits>",
            });
            i += len;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Length of the match of `kind` at the start of `s`, or 0.
fn match_at(s: &[char], kind: MaskKind) -> usize {
    let hex = |j: usize| s.get(j).is_some_and(char::is_ascii_hexdigit);
    let at = |j: usize, c: char| s.get(j) == Some(&c);
    match kind {
        MaskKind::Digits => s.iter().take_while(|c| c.is_ascii_digit()).count(),
        MaskKind::Hex => {
            let n = s.iter().take_while(|c| c.is_ascii_hexdigit()).count();
            let has_digit = s[..n].iter().any(char::is_ascii_digit);
            if n >= 8 && has_digit {
                n
            } else {
                0
            }
        }
        MaskKind::Base64 => {
            let n = s
                .iter()
                .take_while(|c| c.is_ascii_alphanumeric() || **c == '+' || **c == '/')
                .count();
            if n < 40 {
                return 0;
            }
            n + s[n..].iter().take(2).take_while(|c| **c == '=').count()
        }
        MaskKind::Uuid => {
            let groups = [8usize, 4, 4, 4, 12];
            let mut j = 0usize;
            for (g, n) in groups.iter().enumerate() {
                if !(j..j + n).all(hex) {
                    return 0;
                }
                j += n;
                if g < 4 {
                    if !at(j, '-') {
                        return 0;
                    }
                    j += 1;
                }
            }
            j
        }
        MaskKind::Timestamp => timestamp_at(s),
    }
}

/// Length of an RFC 3339 or `YYYY-MM-DD HH:MM[:SS]` time at the start of `s`.
fn timestamp_at(s: &[char]) -> usize {
    let digits = |from: usize, n: usize| {
        (from..from + n).all(|j| s.get(j).is_some_and(char::is_ascii_digit))
    };
    let at = |j: usize, c: char| s.get(j) == Some(&c);
    let date = digits(0, 4) && at(4, '-') && digits(5, 2) && at(7, '-') && digits(8, 2);
    if !date {
        return 0;
    }
    let mut j = 10usize;
    let time = (at(j, 'T') || at(j, ' ')) && digits(j + 1, 2) && at(j + 3, ':') && digits(j + 4, 2);
    if !time {
        return j;
    }
    j += 6;
    if at(j, ':') && digits(j + 1, 2) {
        j += 3;
    }
    if at(j, '.') {
        let frac = s[j + 1..].iter().take_while(|c| c.is_ascii_digit()).count();
        if frac > 0 {
            j += 1 + frac;
        }
    }
    if at(j, 'Z') {
        j += 1;
    } else if (at(j, '+') || at(j, '-')) && digits(j + 1, 2) {
        j += 3;
        if at(j, ':') {
            j += 1;
        }
        if digits(j, 2) {
            j += 2;
        }
    }
    j
}

/// One place where two observations differ.
#[derive(Debug, Clone, PartialEq)]
pub struct Difference {
    pub path: ObsPath,
    /// `None`: the part is missing on that side.
    pub old: Option<Value>,
    pub new: Option<Value>,
}

/// Every place `a` and `b` differ, stopping at the first level where they do.
pub fn diff(a: &Value, b: &Value) -> Result<Vec<Difference>, String> {
    let mut out = Vec::new();
    let mut stack: Vec<(ObsPath, &Value, &Value)> = vec![(Vec::new(), a, b)];
    let mut nodes = 0usize;
    while let Some((path, x, y)) = stack.pop() {
        nodes += 1;
        if nodes > limits::MAX_NODES {
            return Err("observations are too large to compare".into());
        }
        match (x, y) {
            (Value::Object(mx), Value::Object(my)) => {
                let keys: std::collections::BTreeSet<&String> =
                    mx.keys().chain(my.keys()).collect();
                for key in keys.into_iter().rev() {
                    let mut p = path.clone();
                    p.push(Seg::Key(key.clone()));
                    match (mx.get(key), my.get(key)) {
                        (Some(cx), Some(cy)) => stack.push((p, cx, cy)),
                        (cx, cy) => out.push(Difference {
                            path: p,
                            old: cx.cloned(),
                            new: cy.cloned(),
                        }),
                    }
                }
            }
            (Value::Array(ax), Value::Array(ay)) => {
                for i in (0..ax.len().max(ay.len())).rev() {
                    let mut p = path.clone();
                    p.push(Seg::Index(i));
                    match (ax.get(i), ay.get(i)) {
                        (Some(cx), Some(cy)) => stack.push((p, cx, cy)),
                        (cx, cy) => out.push(Difference {
                            path: p,
                            old: cx.cloned(),
                            new: cy.cloned(),
                        }),
                    }
                }
            }
            _ if x == y => {}
            _ => out.push(Difference {
                path,
                old: Some(x.clone()),
                new: Some(y.clone()),
            }),
        }
    }
    out.sort_by(|p, q| p.path.cmp(&q.path));
    Ok(out)
}

/// Paths that differ between runs of one version on one input.
pub fn unstable(runs: &[Value]) -> Result<Vec<ObsPath>, String> {
    let mut out: Vec<ObsPath> = Vec::new();
    if let Some((first, rest)) = runs.split_first() {
        for other in rest {
            for d in diff(first, other)? {
                if !out.contains(&d.path) {
                    out.push(d.path);
                }
            }
        }
    }
    Ok(out)
}

/// True if one path is inside the other, or they are the same.
pub fn overlaps(a: &[Seg], b: &[Seg]) -> bool {
    let n = a.len().min(b.len());
    a[..n] == b[..n]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::PathPattern;
    use serde_json::json;

    fn rule(path: &str, action: Action, masks: &[MaskKind]) -> Rule {
        Rule {
            pattern: PathPattern::parse(path).unwrap(),
            action,
            masks: masks.to_vec(),
            reason: "test".into(),
        }
    }

    #[test]
    fn masks_only_what_looks_like_noise() {
        let ts = mask("at 2026-11-28T19:40:00.123Z ok", &[MaskKind::Timestamp]);
        assert_eq!(ts, "at <timestamp> ok");
        assert_eq!(
            mask("2026-11-28 19:40:00+05:30.", &[MaskKind::Timestamp]),
            "<timestamp>."
        );
        let id = "id 123e4567-e89b-12d3-a456-426614174000!";
        assert_eq!(mask(id, &[MaskKind::Uuid]), "id <uuid>!");
        assert_eq!(
            mask("deadbeef 0deadbeef cafe", &[MaskKind::Hex]),
            "deadbeef <hex> cafe"
        );
        assert_eq!(
            mask("v2 has 15 items", &[MaskKind::Digits]),
            "v2 has <digits> items"
        );
    }

    #[test]
    fn normalize_ignores_sorts_and_masks_at_matching_paths_only() {
        let mut v = json!({
            "stdout": {"at": "2026-01-01T00:00:00Z", "tags": ["b", "a"], "req": "r1", "keep": ["b", "a"]},
            "stderr": ["x"]
        });
        let rules = vec![
            rule("stdout.at", Action::Mask, &[MaskKind::Timestamp]),
            rule("stdout.tags", Action::Sort, &[]),
            rule("stdout.req", Action::Ignore, &[]),
            rule("stderr", Action::Ignore, &[]),
        ];
        let ignored = normalize(&mut v, &rules).unwrap();
        assert_eq!(
            v,
            json!({"stdout": {"at": "<timestamp>", "tags": ["a", "b"], "keep": ["b", "a"]}})
        );
        assert_eq!(ignored.len(), 2);
    }

    #[test]
    fn diff_finds_changed_missing_and_extra_parts() {
        let a = json!({"x": 1, "y": [1, 2], "z": {"k": "v"}});
        let b = json!({"x": 2, "y": [1], "w": true, "z": {"k": "v"}});
        let d = diff(&a, &b).unwrap();
        let paths: Vec<String> = d.iter().map(|d| json::path_text(&d.path)).collect();
        assert_eq!(paths, vec!["w", "x", "y.1"]);
        assert_eq!(d[0].old, None);
        assert_eq!(d[2].new, None);
        assert!(diff(&a, &a).unwrap().is_empty());
        // Type changes are differences too, even when the text looks alike.
        assert_eq!(diff(&json!(1), &json!("1")).unwrap().len(), 1);
    }

    #[test]
    fn unstable_paths_overlap_their_parents_and_children() {
        let runs = vec![
            json!({"a": {"t": 1}, "b": 2}),
            json!({"a": {"t": 2}, "b": 2}),
        ];
        let u = unstable(&runs).unwrap();
        assert_eq!(u.len(), 1);
        assert!(overlaps(&u[0], &[Seg::Key("a".into())]));
        assert!(overlaps(
            &u[0],
            &[Seg::Key("a".into()), Seg::Key("t".into()), Seg::Index(0)]
        ));
        assert!(!overlaps(&u[0], &[Seg::Key("b".into())]));
    }
}
