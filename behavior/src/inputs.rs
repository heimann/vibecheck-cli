//! Inputs: each is one JSON value, tagged with the source it came from.
//! Duplicates (same canonical bytes) are kept once, so a recorded request seen
//! twice is not counted twice toward `shown_broadly`.
//!
//! Generated inputs come from a template and a seed. A template is TOML whose
//! leaves may be generators:
//!
//! ```toml
//! template = { n = { int = [0, 99] }, kind = { pick = ["a", "b"] },
//!              name = { string = { len = [0, 12], chars = "ab c" } },
//!              tags = { array = { len = [0, 3], of = { pick = ["x", "y"] } } } }
//! ```
//!
//! Any other value is copied as is. The same seed always gives the same
//! inputs, so a run can be repeated.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

use crate::json;
use crate::limits;

#[derive(Debug, Clone)]
pub struct Input {
    pub source: String,
    pub canonical: String,
    pub sha256: String,
}

/// Inputs gathered so far, with what was dropped and why.
#[derive(Debug, Default)]
pub struct Gathered {
    pub inputs: Vec<Input>,
    pub duplicates: usize,
    /// Per source: how many it gave, after duplicates.
    pub per_source: Vec<(String, usize)>,
}

impl Gathered {
    /// Adds the JSON lines one source produced. A line that is not JSON or is
    /// too big is an error, never skipped: a silently dropped input would make
    /// the run look broader than it was.
    pub fn add_lines(
        &mut self,
        source: &str,
        text: &str,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        let mut added = 0usize;
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let value = json::from_untrusted(line)
                .map_err(|e| format!("input source `{source}`, line {}: {e}", n + 1))?;
            if self.add(source, value, seen)? {
                added += 1;
            }
        }
        self.per_source.push((source.to_string(), added));
        Ok(())
    }

    pub fn add(
        &mut self,
        source: &str,
        value: Value,
        seen: &mut BTreeSet<String>,
    ) -> Result<bool, String> {
        let canonical = json::canonical(&value)?;
        if canonical.len() > limits::MAX_INPUT_BYTES {
            return Err(format!(
                "input source `{source}`: an input is {} bytes; at most {}",
                canonical.len(),
                limits::MAX_INPUT_BYTES
            ));
        }
        if !seen.insert(canonical.clone()) {
            self.duplicates += 1;
            return Ok(false);
        }
        if self.inputs.len() >= limits::MAX_INPUTS {
            return Err(format!(
                "more than {} inputs; split the comparison",
                limits::MAX_INPUTS
            ));
        }
        let sha256 = json::sha256_hex(canonical.as_bytes());
        self.inputs.push(Input {
            source: source.to_string(),
            canonical,
            sha256,
        });
        Ok(true)
    }
}

/// splitmix64: small, fast, and the same everywhere.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// Uniform in `lo..=hi`.
    pub fn range(&mut self, lo: i64, hi: i64) -> i64 {
        let span = (i128::from(hi) - i128::from(lo) + 1) as u128;
        let pick = u128::from(self.next_u64()) % span;
        (i128::from(lo) + pick as i128) as i64
    }
}

/// Makes `count` inputs from a template. Fails on a malformed generator
/// rather than copying it as a literal.
pub fn generate(template: &toml::Table, count: u32, seed: u64) -> Result<Vec<Value>, String> {
    let template = serde_json::to_value(template).map_err(|e| format!("template: {e}"))?;
    let mut rng = Rng::new(seed);
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        out.push(instantiate(&template, &mut rng)?);
    }
    Ok(out)
}

enum Frame<'a> {
    Visit(&'a Value),
    Array(usize),
    Object(Vec<String>),
}

/// Builds one value with an explicit stack (no recursion).
fn instantiate(template: &Value, rng: &mut Rng) -> Result<Value, String> {
    let mut stack = vec![Frame::Visit(template)];
    let mut built: Vec<Value> = Vec::new();
    let mut steps = 0usize;
    while let Some(frame) = stack.pop() {
        steps += 1;
        if steps > limits::MAX_NODES {
            return Err("template makes values that are too large".into());
        }
        match frame {
            Frame::Visit(v) => visit(v, rng, &mut stack, &mut built)?,
            Frame::Array(len) => {
                let items = built.split_off(built.len() - len);
                built.push(Value::Array(items));
            }
            Frame::Object(keys) => {
                let values = built.split_off(built.len() - keys.len());
                let map: Map<String, Value> = keys.into_iter().zip(values).collect();
                built.push(Value::Object(map));
            }
        }
    }
    built
        .pop()
        .ok_or_else(|| "template made nothing".to_string())
}

fn visit<'a>(
    v: &'a Value,
    rng: &mut Rng,
    stack: &mut Vec<Frame<'a>>,
    built: &mut Vec<Value>,
) -> Result<(), String> {
    match v {
        Value::Object(map) if map.len() == 1 && is_generator(map) => {
            let (kind, arg) = map.iter().next().ok_or("empty generator")?;
            generator(kind, arg, rng, stack, built)
        }
        Value::Object(map) => {
            let keys: Vec<String> = map.keys().cloned().collect();
            stack.push(Frame::Object(keys));
            for child in map.values().rev() {
                stack.push(Frame::Visit(child));
            }
            Ok(())
        }
        Value::Array(items) => {
            stack.push(Frame::Array(items.len()));
            for child in items.iter().rev() {
                stack.push(Frame::Visit(child));
            }
            Ok(())
        }
        scalar => {
            built.push(scalar.clone());
            Ok(())
        }
    }
}

fn is_generator(map: &Map<String, Value>) -> bool {
    map.keys()
        .all(|k| matches!(k.as_str(), "int" | "pick" | "string" | "array" | "bool"))
}

fn generator<'a>(
    kind: &str,
    arg: &'a Value,
    rng: &mut Rng,
    stack: &mut Vec<Frame<'a>>,
    built: &mut Vec<Value>,
) -> Result<(), String> {
    match kind {
        "int" => {
            let (lo, hi) = bounds(arg, "int")?;
            built.push(Value::from(rng.range(lo, hi)));
        }
        "bool" => built.push(Value::Bool(rng.next_u64() & 1 == 1)),
        "pick" => {
            let choices = arg
                .as_array()
                .filter(|a| !a.is_empty())
                .ok_or("`pick` needs a non-empty list")?;
            let i = rng.range(0, choices.len() as i64 - 1) as usize;
            stack.push(Frame::Visit(&choices[i]));
        }
        "string" => built.push(Value::String(string(arg, rng)?)),
        "array" => {
            let len = arg.get("len").ok_or("`array` needs `len`")?;
            let of = arg.get("of").ok_or("`array` needs `of`")?;
            let (lo, hi) = bounds(len, "array len")?;
            if lo < 0 || hi > 1000 {
                return Err("`array` len must be within 0 to 1000".into());
            }
            let n = rng.range(lo, hi) as usize;
            stack.push(Frame::Array(n));
            for _ in 0..n {
                stack.push(Frame::Visit(of));
            }
        }
        other => return Err(format!("unknown generator `{other}`")),
    }
    Ok(())
}

fn bounds(arg: &Value, what: &str) -> Result<(i64, i64), String> {
    let pair = arg.as_array().filter(|a| a.len() == 2);
    let lo = pair.and_then(|a| a[0].as_i64());
    let hi = pair.and_then(|a| a[1].as_i64());
    match (lo, hi) {
        (Some(lo), Some(hi)) if lo <= hi => Ok((lo, hi)),
        _ => Err(format!("`{what}` needs [low, high] with low <= high")),
    }
}

fn string(arg: &Value, rng: &mut Rng) -> Result<String, String> {
    let len = arg.get("len").ok_or("`string` needs `len`")?;
    let (lo, hi) = bounds(len, "string len")?;
    if lo < 0 || hi > 4096 {
        return Err("`string` len must be within 0 to 4096".into());
    }
    let chars: Vec<char> = match arg.get("chars") {
        Some(Value::String(s)) if !s.is_empty() => s.chars().collect(),
        Some(_) => return Err("`string` chars must be a non-empty string".into()),
        None => "abcdefghijklmnopqrstuvwxyz0123456789 -_./:?&=%<>\"'\\é漢😀"
            .chars()
            .collect(),
    };
    let n = rng.range(lo, hi);
    let mut out = String::new();
    for _ in 0..n {
        out.push(chars[rng.range(0, chars.len() as i64 - 1) as usize]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str::<toml::Table>(text).unwrap()
    }

    #[test]
    fn same_seed_same_inputs_and_bounds_hold() {
        let t = table(
            r#"n = { int = [-3, 3] }
k = { pick = ["a", { int = [10, 10] }] }
s = { string = { len = [2, 2], chars = "x" } }
xs = { array = { len = [0, 4], of = { bool = true } } }
fixed = [1, "two"]"#,
        );
        let a = generate(&t, 200, 7).unwrap();
        assert_eq!(a, generate(&t, 200, 7).unwrap());
        assert_ne!(a, generate(&t, 200, 8).unwrap());
        let mut saw_low = false;
        let mut saw_high = false;
        for v in &a {
            let n = v["n"].as_i64().unwrap();
            assert!((-3..=3).contains(&n));
            saw_low |= n == -3;
            saw_high |= n == 3;
            assert!(v["k"] == "a" || v["k"] == 10);
            assert_eq!(v["s"], "xx");
            assert!(v["xs"].as_array().unwrap().len() <= 4);
            assert_eq!(v["fixed"], serde_json::json!([1, "two"]));
        }
        assert!(saw_low && saw_high, "both ends of the range are reachable");
    }

    #[test]
    fn malformed_generators_fail_instead_of_becoming_literals() {
        assert!(generate(&table("n = { int = [3, 1] }"), 1, 0).is_err());
        assert!(generate(&table("n = { pick = [] }"), 1, 0).is_err());
        assert!(generate(&table("n = { array = { of = 1 } }"), 1, 0).is_err());
    }

    #[test]
    fn duplicates_count_once_and_bad_lines_fail() {
        let mut g = Gathered::default();
        let mut seen = BTreeSet::new();
        g.add_lines(
            "rec",
            "{\"b\":1,\"a\":2}\n\n{\"a\":2,\"b\":1}\n3\n",
            &mut seen,
        )
        .unwrap();
        assert_eq!(g.inputs.len(), 2);
        assert_eq!(g.duplicates, 1);
        assert!(g.add_lines("rec", "{nope", &mut seen).is_err());
    }
}
