//! The Rust property harness. A property draws its input from a [`Gen`],
//! which records every choice on a tape. A seed fixes the tape, so a case
//! reproduces from its seed; shrinking edits the tape (shorter, then smaller
//! numbers) and keeps an edit only if the property still fails, so a failure
//! ends as a small input. Faults are choices too: [`Gen::fault`] draws one,
//! so shrinking also removes the faults a failure does not need.
//!
//! This module is pure: it returns report lines and never touches the OS.
//! [`crate::host::check`] runs it under the driver.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};

use serde_json::{json, Value};

use crate::digest::{chain_next, chain_start, is_checkpoint, property_seed};
use crate::limits::{DEFAULT_MAX_SHRINKS, MAX_DRAWS};
use crate::regressions::Entry;
use crate::report::{Line, Outcome};

/// SplitMix64, the same generator vibecheck's own simulator uses.
#[derive(Debug, Clone)]
pub struct Rng {
    state: u64,
}

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng { state: seed }
    }

    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// Where a property's input comes from.
pub struct Gen {
    rng: Option<Rng>,
    given: Vec<u64>,
    tape: Vec<u64>,
    labels: Vec<String>,
    notes: Vec<String>,
    discarded: bool,
    overrun: bool,
}

impl Gen {
    fn fresh(rng: Rng) -> Gen {
        Gen::with(Some(rng), Vec::new())
    }

    fn replaying(tape: Vec<u64>) -> Gen {
        Gen::with(None, tape)
    }

    fn with(rng: Option<Rng>, given: Vec<u64>) -> Gen {
        Gen {
            rng,
            given,
            tape: Vec::new(),
            labels: Vec::new(),
            notes: Vec::new(),
            discarded: false,
            overrun: false,
        }
    }

    /// One choice in `0..=max`. Past the end of a replayed tape, 0: the
    /// smallest choice, which is what shrinking wants.
    pub fn choice(&mut self, max: u64) -> u64 {
        if self.tape.len() >= MAX_DRAWS {
            self.overrun = true;
            return 0;
        }
        let i = self.tape.len();
        let v = match &mut self.rng {
            Some(rng) if max == u64::MAX => rng.next_u64(),
            Some(rng) => rng.next_u64() % (max + 1),
            None => self.given.get(i).copied().unwrap_or(0).min(max),
        };
        self.tape.push(v);
        v
    }

    /// Uniform in `lo..=hi`, shrinking toward `lo`.
    pub fn u64_in(&mut self, lo: u64, hi: u64) -> u64 {
        assert!(lo <= hi, "u64_in: lo > hi");
        lo + self.choice(hi - lo)
    }

    pub fn usize_in(&mut self, lo: usize, hi: usize) -> usize {
        self.u64_in(lo as u64, hi as u64) as usize
    }

    /// Uniform in `lo..=hi`, shrinking toward 0 when 0 is in range, else `lo`.
    pub fn i64_in(&mut self, lo: i64, hi: i64) -> i64 {
        assert!(lo <= hi, "i64_in: lo > hi");
        if lo <= 0 && 0 <= hi {
            // A sign, then a size, so the size shrinks toward 0 on either side.
            let negative = lo < 0 && (hi == 0 || self.choice(1) == 1);
            if negative {
                -(self.choice(lo.unsigned_abs()) as i64)
            } else {
                self.choice(hi as u64) as i64
            }
        } else {
            lo + self.choice(hi.abs_diff(lo)) as i64
        }
    }

    /// True with probability `per_mille / 1000`; shrinks to false.
    pub fn bool(&mut self, per_mille: u64) -> bool {
        self.choice(999) >= 1000 - per_mille.min(1000)
    }

    /// One of `items`, shrinking toward the first.
    pub fn pick<T: Clone>(&mut self, items: &[T]) -> T {
        assert!(!items.is_empty(), "pick from nothing");
        items[self.choice(items.len() as u64 - 1) as usize].clone()
    }

    /// A list of `min..=max` items, shrinking toward fewer. Before each item
    /// past `min` it draws a 0-or-1 "one more" flag, so an item and its flag
    /// are one block of choices that shrinking can delete, and a 0 flag ends
    /// the list there. A fresh list's length is uniform in `min..=max`.
    pub fn vec<T>(
        &mut self,
        min: usize,
        max: usize,
        mut item: impl FnMut(&mut Gen) -> T,
    ) -> Vec<T> {
        assert!(min <= max, "vec: min > max");
        let target = match &mut self.rng {
            Some(rng) => min as u64 + rng.next_u64() % (max as u64 - min as u64 + 1),
            None => 0,
        };
        let mut out = Vec::new();
        while out.len() < max {
            if out.len() >= min && self.flag((out.len() as u64) < target) == 0 {
                break;
            }
            out.push(item(self));
        }
        out
    }

    /// A 0-or-1 choice whose fresh value is `fresh`, not random.
    fn flag(&mut self, fresh: bool) -> u64 {
        if self.tape.len() >= MAX_DRAWS {
            self.overrun = true;
            return 0;
        }
        let i = self.tape.len();
        let v = match self.rng {
            Some(_) => u64::from(fresh),
            None => self.given.get(i).copied().unwrap_or(0).min(1),
        };
        self.tape.push(v);
        v
    }

    /// An injected fault: true with probability `per_mille / 1000`, labeled
    /// `fault:<name>` when it fires. Shrinks to no fault.
    pub fn fault(&mut self, name: &str, per_mille: u64) -> bool {
        let fire = self.bool(per_mille);
        if fire {
            self.label(&format!("fault:{name}"));
        }
        fire
    }

    /// Counts this case under `label`, for coverage rules.
    pub fn label(&mut self, label: &str) {
        if !self.labels.iter().any(|l| l == label) {
            self.labels.push(label.to_string());
        }
    }

    /// Adds to how the input is shown to people when it fails.
    pub fn note(&mut self, text: impl Into<String>) {
        self.notes.push(text.into());
    }

    /// Throws the case away when `ok` is false: `g.assume(x > 0)?`.
    pub fn assume(&mut self, ok: bool) -> Result<(), String> {
        if ok {
            Ok(())
        } else {
            self.discarded = true;
            Err("discarded".into())
        }
    }

    fn tape_text(&self) -> String {
        let parts: Vec<String> = self.tape.iter().map(u64::to_string).collect();
        format!("[{}]", parts.join(","))
    }

    fn shown(&self) -> String {
        if self.notes.is_empty() {
            format!("choices {}", self.tape_text())
        } else {
            self.notes.join("; ")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Case {
    Pass,
    Discard,
    Fail(String),
}

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// Installs, once, a panic hook that stays silent while a property runs, so
/// shrinking does not print one panic per attempt.
fn quiet_panics() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !QUIET.with(Cell::get) {
                previous(info);
            }
        }));
    });
}

fn run_case<P>(prop: &P, g: &mut Gen) -> Case
where
    P: Fn(&mut Gen) -> Result<(), String>,
{
    QUIET.with(|q| q.set(true));
    let result = catch_unwind(AssertUnwindSafe(|| prop(g)));
    QUIET.with(|q| q.set(false));
    if g.overrun {
        return Case::Fail(format!("the property drew more than {MAX_DRAWS} choices"));
    }
    if g.discarded {
        return Case::Discard;
    }
    match result {
        Ok(Ok(())) => Case::Pass,
        Ok(Err(m)) => Case::Fail(m),
        Err(panic) => Case::Fail(panic_message(panic.as_ref())),
    }
}

fn panic_message(p: &(dyn std::any::Any + Send)) -> String {
    let text = p
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "the property panicked".into());
    format!("panicked: {text}")
}

/// How one property runs.
#[derive(Debug, Clone)]
pub struct Settings {
    pub base_seed: u64,
    /// Cases that must reach the property (discards not counted).
    pub cases: u64,
    /// Generated inputs tried in all, discards included.
    pub max_tries: u64,
    pub max_shrinks: u64,
}

impl Settings {
    pub fn new(base_seed: u64, cases: u64) -> Settings {
        Settings {
            base_seed,
            cases,
            max_tries: cases.saturating_mul(10).max(100),
            max_shrinks: DEFAULT_MAX_SHRINKS,
        }
    }
}

pub const RUNNER: &str = "vibecheck-sim-rust";

/// Runs one property: replays its kept failures, then generates cases until
/// `cases` reached it or one failed, shrinking the failure. Returns the
/// report lines, in order.
pub fn run_property<P>(name: &str, s: &Settings, kept: &[Entry], prop: P) -> Vec<Line>
where
    P: Fn(&mut Gen) -> Result<(), String>,
{
    quiet_panics();
    let seed = property_seed(s.base_seed, name);
    let mut lines = vec![Line::Start {
        property: name.into(),
        runner: RUNNER.into(),
        seed: seed.to_string(),
        cases: s.cases,
    }];
    for e in kept.iter().filter(|e| e.property == name) {
        lines.push(replay_kept(name, e, &prop));
    }
    let mut rng = Rng::new(u64::from(seed));
    let mut tally = Tally::new();
    let mut tries = 0u64;
    while tally.reached() < s.cases && tries < s.max_tries {
        tries += 1;
        let mut g = Gen::fresh(Rng::new(rng.next_u64()));
        let case = run_case(&prop, &mut g);
        if case == Case::Discard {
            tally.discarded += 1;
            continue;
        }
        tally.reach(&g);
        match case {
            Case::Fail(first) => {
                tally.failed = 1;
                lines.push(shrink_failure(
                    name,
                    seed,
                    tally.reached(),
                    g.tape,
                    first,
                    s,
                    &prop,
                ));
                break;
            }
            _ => tally.passed += 1,
        }
    }
    lines.push(tally.end(name));
    lines
}

fn replay_kept<P>(name: &str, e: &Entry, prop: &P) -> Line
where
    P: Fn(&mut Gen) -> Result<(), String>,
{
    let (outcome, message) = match tape_of(&e.replay) {
        None => (
            Outcome::Fail,
            Some("replay data is not a Rust harness tape".to_string()),
        ),
        Some(tape) => match run_case(prop, &mut Gen::replaying(tape)) {
            Case::Pass => (Outcome::Pass, None),
            Case::Discard => (Outcome::Discard, None),
            Case::Fail(m) => (Outcome::Fail, Some(m)),
        },
    };
    Line::Regression {
        property: name.into(),
        id: e.id.clone(),
        outcome,
        message,
    }
}

fn tape_of(replay: &Value) -> Option<Vec<u64>> {
    replay
        .get("tape")?
        .as_array()?
        .iter()
        .map(Value::as_u64)
        .collect()
}

struct Tally {
    passed: u64,
    failed: u64,
    discarded: u64,
    labels: BTreeMap<String, u64>,
    chain: String,
    checkpoints: BTreeMap<String, String>,
}

impl Tally {
    fn new() -> Tally {
        Tally {
            passed: 0,
            failed: 0,
            discarded: 0,
            labels: BTreeMap::new(),
            chain: chain_start(),
            checkpoints: BTreeMap::new(),
        }
    }

    fn reached(&self) -> u64 {
        self.passed + self.failed
    }

    /// Records a case that reached the property, before its outcome is counted.
    fn reach(&mut self, g: &Gen) {
        self.chain = chain_next(&self.chain, &g.tape_text());
        let n = self.reached() + 1;
        if is_checkpoint(n) {
            self.checkpoints.insert(n.to_string(), self.chain.clone());
        }
        for l in &g.labels {
            *self.labels.entry(l.clone()).or_insert(0) += 1;
        }
    }

    fn end(self, name: &str) -> Line {
        Line::End {
            property: name.into(),
            passed: self.passed,
            discarded: self.discarded,
            failed: self.failed,
            labels: self.labels,
            digest: self.chain,
            checkpoints: self.checkpoints,
        }
    }
}

fn shrink_failure<P>(
    name: &str,
    seed: u32,
    case: u64,
    tape: Vec<u64>,
    first: String,
    s: &Settings,
    prop: &P,
) -> Line
where
    P: Fn(&mut Gen) -> Result<(), String>,
{
    let (tape, shrinks) = shrink(tape, s.max_shrinks, prop);
    let mut g = Gen::replaying(tape);
    let message = match run_case(prop, &mut g) {
        Case::Fail(m) => m,
        // Cannot happen for a deterministic property; say so rather than hide it.
        _ => {
            format!("{first} (the shrunk input did not fail again: is the property deterministic?)")
        }
    };
    Line::Failure {
        property: name.into(),
        seed: seed.to_string(),
        case,
        input: g.shown(),
        shrinks,
        replay: json!({ "tape": g.tape }),
        message,
    }
}

/// Shorter tapes first, then smaller ones.
fn better(a: &[u64], b: &[u64]) -> bool {
    (a.len(), a) < (b.len(), b)
}

/// Shrinks a failing tape. Returns the smallest failing tape found and how
/// many property runs it took. No recursion; at most `budget` runs.
///
/// Each pass sweeps the tape once per kind of edit and keeps every edit that
/// still fails in place, rather than starting over after each one: a case
/// with hundreds of choices would otherwise spend its whole budget retrying
/// deletions that already failed. Passes repeat until one changes nothing.
fn shrink<P>(best: Vec<u64>, budget: u64, prop: &P) -> (Vec<u64>, u64)
where
    P: Fn(&mut Gen) -> Result<(), String>,
{
    let mut s = Shrinker {
        best,
        runs: 0,
        budget,
    };
    let mut changed = true;
    while changed && s.runs < s.budget {
        changed = false;
        for k in [8usize, 4, 2, 1] {
            changed |= s.delete_chunks(k, prop);
        }
        changed |= s.delete_and_decrement(prop);
        changed |= s.lower_values(prop);
        changed |= s.swap_later(prop);
    }
    (s.best, s.runs)
}

struct Shrinker {
    best: Vec<u64>,
    runs: u64,
    budget: u64,
}

impl Shrinker {
    /// Keeps `candidate` if it still fails and is smaller. The property may
    /// draw less than the candidate offers, so what it really drew is kept.
    fn try_keep<P>(&mut self, candidate: Vec<u64>, prop: &P) -> bool
    where
        P: Fn(&mut Gen) -> Result<(), String>,
    {
        if self.runs >= self.budget || !better(&candidate, &self.best) {
            return false;
        }
        self.runs += 1;
        let mut g = Gen::replaying(candidate);
        if matches!(run_case(prop, &mut g), Case::Fail(_)) && better(&g.tape, &self.best) {
            self.best = g.tape;
            return true;
        }
        false
    }

    fn delete_chunks<P>(&mut self, k: usize, prop: &P) -> bool
    where
        P: Fn(&mut Gen) -> Result<(), String>,
    {
        let mut changed = false;
        let mut i = self.best.len();
        while i > 0 && self.runs < self.budget {
            i -= 1;
            if i + k > self.best.len() {
                continue;
            }
            let mut c = self.best[..i].to_vec();
            c.extend_from_slice(&self.best[i + k..]);
            changed |= self.try_keep(c, prop);
        }
        changed
    }

    /// Drops a choice and lowers an earlier one by 1: one item out of a
    /// list together with its length. Tries only the nearest earlier
    /// choices, where a list's length is.
    fn delete_and_decrement<P>(&mut self, prop: &P) -> bool
    where
        P: Fn(&mut Gen) -> Result<(), String>,
    {
        let mut changed = false;
        let mut i = self.best.len();
        while i > 1 && self.runs < self.budget {
            i -= 1;
            for j in (i.saturating_sub(8)..i).rev() {
                if i >= self.best.len() || self.best[j] == 0 {
                    continue;
                }
                let mut c = self.best.clone();
                c.remove(i);
                c[j] -= 1;
                if self.try_keep(c, prop) {
                    changed = true;
                    break;
                }
            }
        }
        changed
    }

    /// Each choice: 0 first, then a binary search for the smallest value
    /// that still fails.
    fn lower_values<P>(&mut self, prop: &P) -> bool
    where
        P: Fn(&mut Gen) -> Result<(), String>,
    {
        let mut changed = false;
        let mut i = 0;
        while i < self.best.len() && self.runs < self.budget {
            let v = self.best[i];
            if v > 0 && !self.set(i, 0, prop) {
                // Smallest failing value is in (lo, hi]; hi fails.
                let (mut lo, mut hi) = (0u64, v);
                while hi - lo > 1 && self.runs < self.budget && i < self.best.len() {
                    let mid = lo + (hi - lo) / 2;
                    if self.set(i, mid, prop) {
                        hi = mid;
                    } else {
                        lo = mid;
                    }
                }
            }
            changed |= i < self.best.len() && self.best[i] < v;
            i += 1;
        }
        changed
    }

    /// Moves a larger choice after a smaller one nearby, so equal-sized
    /// failures settle on the same, smallest-first order.
    fn swap_later<P>(&mut self, prop: &P) -> bool
    where
        P: Fn(&mut Gen) -> Result<(), String>,
    {
        let mut changed = false;
        for i in 0..self.best.len() {
            for j in i + 1..self.best.len().min(i + 9) {
                if self.runs >= self.budget || j >= self.best.len() {
                    return changed;
                }
                if self.best[i] > self.best[j] {
                    let mut c = self.best.clone();
                    c.swap(i, j);
                    changed |= self.try_keep(c, prop);
                }
            }
        }
        changed
    }

    fn set<P>(&mut self, i: usize, v: u64, prop: &P) -> bool
    where
        P: Fn(&mut Gen) -> Result<(), String>,
    {
        let mut c = self.best.clone();
        c[i] = v;
        self.try_keep(c, prop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::regressions::id_of;
    use crate::report;

    fn lines_text(lines: &[Line]) -> Vec<String> {
        lines
            .iter()
            .map(|l| serde_json::to_string(l).unwrap())
            .collect()
    }

    fn parsed(lines: &[Line]) -> report::Report {
        let text = lines_text(lines);
        report::parse(text.iter().map(String::as_str)).unwrap()
    }

    /// A planted bug: lists of 3 or more that hold a number of 300 or more fail.
    fn planted(g: &mut Gen) -> Result<(), String> {
        let xs = g.vec(0, 40, |g| g.u64_in(0, 500));
        if xs.len() >= 3 && xs.iter().any(|x| *x >= 300) {
            return Err(format!("bad list {xs:?}"));
        }
        Ok(())
    }

    #[test]
    fn a_failure_shrinks_to_a_small_input_and_replays() {
        let s = Settings::new(3, 5000);
        let r = parsed(&run_property("planted", &s, &[], planted));
        let p = r.get("planted").unwrap();
        assert_eq!(p.end.failed, 1, "the planted bug was not found");
        let f = &p.failures[0];
        let tape = tape_of(&f.replay).unwrap();
        // The smallest failing input, worked out by hand: three items, the
        // first two 0, the last exactly 300, each after a "one more" flag,
        // then the flag that ends the list.
        assert_eq!(tape, vec![1, 0, 1, 0, 1, 300, 0], "not shrunk: {}", f.input);
        assert_eq!(f.message, "bad list [0, 0, 300]");
        // The kept tape fails again on replay, and passes once the bug is fixed.
        let replay = f.replay.clone();
        let entry = Entry {
            property: "planted".into(),
            id: id_of("planted", &replay),
            replay,
            input: f.input.clone(),
            message: f.message.clone(),
            seed: f.seed.clone(),
        };
        let again = parsed(&run_property(
            "planted",
            &Settings::new(9, 10),
            std::slice::from_ref(&entry),
            planted,
        ));
        assert_eq!(again.properties[0].regressions[0].1, Outcome::Fail);
        let fixed = |g: &mut Gen| {
            let _ = g.vec(0, 40, |g| g.u64_in(0, 500));
            Ok(())
        };
        let after = parsed(&run_property(
            "planted",
            &Settings::new(9, 10),
            &[entry],
            fixed,
        ));
        assert_eq!(after.properties[0].regressions[0].1, Outcome::Pass);
    }

    #[test]
    fn the_same_seed_gives_the_same_inputs_and_a_prefix_matches() {
        let prop = |g: &mut Gen| {
            let n = g.u64_in(0, 1_000_000);
            if g.fault("drop", 100) {
                g.label("dropped");
            }
            g.label(if n.is_multiple_of(2) { "even" } else { "odd" });
            Ok(())
        };
        let a = parsed(&run_property("p", &Settings::new(5, 1000), &[], prop));
        let b = parsed(&run_property("p", &Settings::new(5, 1000), &[], prop));
        let short = parsed(&run_property("p", &Settings::new(5, 100), &[], prop));
        let other = parsed(&run_property("p", &Settings::new(6, 1000), &[], prop));
        let (a, b, short, other) = (
            &a.properties[0],
            &b.properties[0],
            &short.properties[0],
            &other.properties[0],
        );
        assert_eq!(a.end, b.end);
        assert_eq!(a.end.checkpoints.get(&100), Some(&short.end.digest));
        assert_ne!(a.end.digest, other.end.digest);
        let faults = a.end.labels["fault:drop"];
        assert!(
            (50..=150).contains(&faults),
            "fault fired {faults} of 1000 times"
        );
        assert_eq!(a.end.labels["even"] + a.end.labels["odd"], 1000);
    }

    #[test]
    fn discards_do_not_count_and_panics_are_failures() {
        let picky = |g: &mut Gen| {
            let n = g.u64_in(0, 9);
            g.assume(n < 5)?;
            Ok(())
        };
        let r = parsed(&run_property("picky", &Settings::new(1, 200), &[], picky));
        assert_eq!(r.properties[0].end.passed, 200);
        assert!(r.properties[0].end.discarded > 100);
        let boom = |g: &mut Gen| {
            let n = g.u64_in(0, 100);
            assert!(n < 50, "n was {n}");
            Ok(())
        };
        let r = parsed(&run_property("boom", &Settings::new(1, 200), &[], boom));
        let f = &r.properties[0].failures[0];
        assert!(
            f.message.contains("n was 50"),
            "shrunk to the boundary: {}",
            f.message
        );
    }

    #[test]
    fn faults_shrink_away_when_the_failure_does_not_need_them() {
        let prop = |g: &mut Gen| {
            let noisy = g.fault("noise", 500);
            let n = g.u64_in(0, 1000);
            let _ = noisy;
            if n > 900 {
                Err("too big".into())
            } else {
                Ok(())
            }
        };
        let r = parsed(&run_property("f", &Settings::new(2, 2000), &[], prop));
        let tape = tape_of(&r.properties[0].failures[0].replay).unwrap();
        assert_eq!(tape, vec![0, 901]);
    }

    #[test]
    fn negative_numbers_shrink_toward_zero() {
        let prop = |g: &mut Gen| {
            let n = g.i64_in(-1000, 1000);
            if n < -10 {
                Err(format!("{n}"))
            } else {
                Ok(())
            }
        };
        let r = parsed(&run_property("neg", &Settings::new(4, 2000), &[], prop));
        assert_eq!(r.properties[0].failures[0].message, "-11");
    }
}
