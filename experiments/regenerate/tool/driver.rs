// Runs the original ("reference") and a regenerated ("candidate") module on
// the same generated inputs and prints every input where they behave
// differently, one JSON object per line. The subject's compare.rs supplies
// `inputs`, `show`, and the `run!` macro; this file is shared by all subjects.

#[path = "reference.rs"]
#[allow(dead_code, clippy::all)]
mod reference;
#[path = "candidate.rs"]
#[allow(dead_code, unused, clippy::all)]
mod candidate;

include!("compare.rs");

use std::panic::{catch_unwind, AssertUnwindSafe};

/// What one call did: returned a value, returned an error, or panicked.
#[derive(PartialEq)]
enum Outcome {
    Value(String),
    Error(String),
    Panic(String),
}

fn outcome(f: impl FnOnce() -> Result<String, String>) -> Outcome {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => Outcome::Value(v),
        Ok(Err(e)) => Outcome::Error(e),
        Err(p) => Outcome::Panic(
            p.downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default(),
        ),
    }
}

fn describe(o: &Outcome) -> String {
    match o {
        Outcome::Value(v) => format!("value {v}"),
        Outcome::Error(e) => format!("error {e}"),
        Outcome::Panic(p) => format!("panic {p}"),
    }
}

/// The kind of difference, from least to most serious for a gate.
fn category(r: &Outcome, c: &Outcome) -> Option<&'static str> {
    use Outcome::*;
    match (r, c) {
        (a, b) if a == b => None,
        (Error(_), Error(_)) => Some("error_text"),
        (Panic(_), Panic(_)) => None,
        (Value(_), Value(_)) => Some("value"),
        (Error(_), Value(_)) => Some("accepts_rejected"),
        (Value(_), Error(_)) => Some("rejects_accepted"),
        (_, Panic(_)) => Some("candidate_panics"),
        (Panic(_), _) => Some("reference_panics"),
    }
}

fn json(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{7f}' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn clip(s: String) -> String {
    if s.chars().count() <= 400 {
        return s;
    }
    let head: String = s.chars().take(400).collect();
    format!("{head}... ({} chars)", s.chars().count())
}

fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let n: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(20_000);
    let all = inputs(n);
    for (i, input) in all.iter().enumerate() {
        let r = outcome(|| run!(reference, input));
        let c = outcome(|| run!(candidate, input));
        if let Some(cat) = category(&r, &c) {
            println!(
                "{{\"index\":{i},\"category\":{},\"input\":{},\"reference\":{},\"candidate\":{}}}",
                json(cat),
                json(&clip(show(input))),
                json(&clip(describe(&r))),
                json(&clip(describe(&c)))
            );
        }
    }
    println!("{{\"inputs\":{}}}", all.len());
}

/// A small deterministic generator (SplitMix64), so every run sees the same inputs.
struct Rng(u64);

#[allow(dead_code)]
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len() as u64) as usize]
    }
}
