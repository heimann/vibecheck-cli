//! Works out each claim's state at one commit from the stored records,
//! following contract 1's table, and says it in plain words.

use std::collections::{BTreeMap, BTreeSet};

use crate::claims::{meets, Claim, STRENGTHS};
use crate::record::{short, Input, ProofBody, Record, Verdict};

/// A claim's hashes and inputs, recomputed at the commit asked about.
pub struct Current {
    pub claim_sha256: String,
    pub deps_sha256: String,
    pub inputs: Vec<Input>,
}

/// A record found on disk: its directory, and what checking it gave.
pub struct Found {
    pub dir: String,
    pub checked: Result<(Record, Verdict), String>,
}

pub struct View {
    pub id: String,
    pub says: String,
    pub kind: String,
    pub required: String,
    pub state: &'static str,
    /// The record that decides the state, when one does.
    pub counted: Option<(String, Record, Verdict)>,
    /// For a claim that requires `proved`: the independent test, simulation
    /// or comparison record that holds beside the proof (contract 8).
    pub witness: Option<(String, Record, Verdict)>,
    pub reasons: Vec<String>,
    pub cant_tell: Vec<String>,
    pub caveats: Vec<String>,
    /// `new` or `changed` against the base, when the base had a claims file.
    pub since_base: Option<&'static str>,
}

impl View {
    pub fn holds(&self) -> bool {
        self.state == "holds"
    }
}

pub fn evaluate(
    claims: &[Claim],
    current: &BTreeMap<String, Current>,
    found: &BTreeMap<String, Vec<Found>>,
    base: Option<&[Claim]>,
) -> Vec<View> {
    let mut views: Vec<View> = claims
        .iter()
        .map(|c| {
            one(
                c,
                current.get(&c.id),
                found.get(&c.id).map_or(&[][..], Vec::as_slice),
                base,
            )
        })
        .collect();
    // `needs`: settle in at most one pass per claim, without recursion.
    for _ in 0..claims.len() {
        let holding: BTreeSet<String> = views
            .iter()
            .filter(|v| v.holds())
            .map(|v| v.id.clone())
            .collect();
        let mut changed = false;
        for (v, c) in views.iter_mut().zip(claims) {
            if let Some(n) = c
                .needs
                .iter()
                .find(|n| !holding.contains(*n))
                .filter(|_| v.holds())
            {
                v.state = "blocked";
                v.reasons
                    .push(format!("it needs {n:?}, which does not hold"));
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    if let Some(base) = base {
        for b in base.iter().filter(|b| !claims.iter().any(|c| c.id == b.id)) {
            views.push(View {
                id: b.id.clone(),
                says: b.says.clone(),
                kind: b.kind().unwrap_or("none").to_string(),
                required: b.required_strength.clone(),
                state: "retired",
                counted: None,
                witness: None,
                reasons: vec!["it was in the base's claims file and is gone now; a person should agree to drop it".into()],
                cant_tell: vec![],
                caveats: vec![],
                since_base: None,
            });
        }
    }
    views
}

fn one(c: &Claim, cur: Option<&Current>, found: &[Found], base: Option<&[Claim]>) -> View {
    let mut v = View {
        id: c.id.clone(),
        says: c.says.clone(),
        kind: c.kind().unwrap_or("none").to_string(),
        required: c.required_strength.clone(),
        state: "unproven",
        counted: None,
        witness: None,
        reasons: vec![],
        cant_tell: vec![],
        caveats: vec![],
        since_base: base.and_then(|b| since_base(c, b)),
    };
    if c.narrowed() {
        v.caveats
            .push("that depends_on lists everything it depends on".into());
    }
    let Some(cur) = cur else {
        v.reasons
            .push("its hashes could not be worked out at this commit".into());
        return v;
    };
    let mut valid: Vec<(&str, &Record, &Verdict)> = Vec::new();
    for f in found {
        match &f.checked {
            Ok((r, verdict)) => valid.push((&f.dir, r, verdict)),
            Err(e) => v.cant_tell.push(format!("{}: {e}", f.dir)),
        }
    }
    let mut here: Vec<(&str, &Record, &Verdict)> = valid
        .iter()
        .copied()
        .filter(|(_, r, _)| {
            r.claim.claim_sha256 == cur.claim_sha256 && r.subject.deps_sha256 == cur.deps_sha256
        })
        .collect();
    here.sort_by(|a, b| b.1.produced_at.cmp(&a.1.produced_at));
    let pick = here
        .iter()
        .find(|(_, _, x)| x.outcome == "broken")
        .or_else(|| {
            here.iter()
                .find(|(_, _, x)| x.strength.is_some_and(|s| meets(s, &c.required_strength)))
        })
        .or_else(|| here.iter().find(|(_, _, x)| x.outcome == "holds"))
        .or_else(|| here.first());
    if let Some((dir, r, x)) = pick {
        decide(&mut v, c, dir, r, x);
        if v.holds() && c.required_strength == "proved" {
            second_witness(&mut v, &here);
        }
        return v;
    }
    if let Some((_, r, _)) = valid
        .iter()
        .max_by(|a, b| a.1.produced_at.cmp(&b.1.produced_at))
    {
        stale(&mut v, r, cur);
        return v;
    }
    v.reasons.push("there is no evidence for it yet".into());
    v
}

fn decide(v: &mut View, c: &Claim, dir: &str, r: &Record, x: &Verdict) {
    {
        v.state = match (x.outcome, x.strength) {
            ("broken", _) => "broken",
            ("holds", Some(s)) if meets(s, &c.required_strength) => "holds",
            ("holds", _) => "weak",
            _ => "unproven",
        };
        match v.state {
            "weak" => v.reasons.push(format!(
                "its evidence is {:?}, below the {:?} it requires",
                x.strength.unwrap_or_default(),
                c.required_strength
            )),
            "unproven" => {
                v.reasons
                    .push("the latest attempt at this exact code did not establish it:".into());
                v.reasons.extend(x.why_not.iter().map(|w| format!("  {w}")));
            }
            "broken" => v.reasons.extend(x.why_not.iter().cloned()),
            _ => {}
        }
        v.counted = Some((dir.to_string(), r.clone(), x.clone()));
    }
}

/// A proof shows the code meets its own definitions, not that they mean the
/// sentence, so a `proved` claim also needs a holding test, simulation or
/// comparison at the same dependencies (contract 8). Without one it is weak.
fn second_witness(v: &mut View, here: &[(&str, &Record, &Verdict)]) {
    let found = here.iter().find(|(_, r, x)| {
        matches!(r.kind.as_str(), "test" | "simulation" | "comparison")
            && x.outcome == "holds"
            && x.strength.is_some_and(|s| meets(s, "checked"))
    });
    match found {
        Some((dir, r, x)) => {
            v.witness = Some((dir.to_string(), (*r).clone(), (*x).clone()));
            v.caveats.push(
                "that its second witness was written independently of the proof's definitions (self-reported)".into(),
            );
        }
        None => {
            v.state = "weak";
            v.reasons.push(
                "a proof alone is weak: it also needs a holding test, simulation or comparison at the same files, written independently of the proof's definitions".into(),
            );
        }
    }
}

fn stale(v: &mut View, r: &Record, cur: &Current) {
    {
        v.state = "stale";
        if r.claim.claim_sha256 != cur.claim_sha256 {
            v.reasons.push("the claim's definition changed after its last evidence; a person should read the change".into());
        }
        if r.subject.deps_sha256 != cur.deps_sha256 {
            let changed = changed_inputs(&old_inputs(r), &cur.inputs);
            v.reasons.push(format!(
                "files it depends on changed since its last evidence at {}: {}",
                short(&r.subject.commit),
                changed.join(", ")
            ));
        }
    }
}

fn since_base(c: &Claim, base: &[Claim]) -> Option<&'static str> {
    match base.iter().find(|b| b.id == c.id) {
        None => Some("new"),
        Some(b) if b != c => Some("changed"),
        Some(_) => None,
    }
}

fn old_inputs(r: &Record) -> Vec<Input> {
    r.body
        .get("inputs")
        .and_then(|i| serde_json::from_value(i.clone()).ok())
        .unwrap_or_default()
}

fn changed_inputs(old: &[Input], new: &[Input]) -> Vec<String> {
    let o: BTreeMap<&str, &Input> = old.iter().map(|i| (i.path.as_str(), i)).collect();
    let n: BTreeMap<&str, &Input> = new.iter().map(|i| (i.path.as_str(), i)).collect();
    let mut out = Vec::new();
    for (p, i) in &n {
        match o.get(p) {
            None => out.push(format!("{p} (added)")),
            Some(x) if x != i => out.push(p.to_string()),
            Some(_) => {}
        }
    }
    out.extend(
        o.keys()
            .filter(|p| !n.contains_key(*p))
            .map(|p| format!("{p} (removed)")),
    );
    if out.is_empty() {
        out.push("(the record does not list its inputs)".into());
    }
    out
}

pub fn plain_strength(label: &str) -> &'static str {
    STRENGTHS
        .iter()
        .find(|(s, _)| *s == label)
        .map_or("", |(_, p)| *p)
}

/// The summary `vibecheck-proof status` prints.
pub fn render(views: &[View], commit: &str) -> String {
    let mut out = format!("Claims at {}:\n", short(commit));
    for v in views {
        let label = match &v.counted {
            Some((_, _, x)) if v.holds() => {
                format!("holds: {} (self-signed)", x.strength.unwrap_or_default())
            }
            _ => v.state.to_string(),
        };
        let since = v
            .since_base
            .map(|s| format!("  [{s} since base]"))
            .unwrap_or_default();
        out.push_str(&format!("\n{:<26} {label}{since}\n", v.id));
        out.push_str(&format!("  {}\n", v.says));
        if v.holds() {
            if let Some((_, r, x)) = &v.counted {
                out.push_str(&format!(
                    "  Evidence: {} at {}, meaning {}.\n",
                    r.kind,
                    short(&r.subject.commit),
                    plain_strength(x.strength.unwrap_or_default())
                ));
                if let Some((_, w, wx)) = &v.witness {
                    out.push_str(&format!(
                        "  Second witness: {} at {}, meaning {}.\n",
                        w.kind,
                        short(&w.subject.commit),
                        plain_strength(wx.strength.unwrap_or_default())
                    ));
                }
                if let Ok(b) = serde_json::from_value::<ProofBody>(r.body.clone()) {
                    let names: Vec<&str> = b.functions.iter().map(|f| f.name.as_str()).collect();
                    out.push_str(&format!(
                        "  Verus {} (strict) proved {} ({} items checked, 0 errors).\n",
                        b.checker.version,
                        names.join(", "),
                        b.checker.verified
                    ));
                }
            }
        } else {
            out.push_str(&format!(
                "  Requires: {} ({}).\n",
                v.required,
                plain_strength(&v.required)
            ));
        }
        for r in &v.reasons {
            out.push_str(&format!("  {r}\n"));
        }
        if v.since_base == Some("changed") {
            out.push_str("  Its definition changed since the base: a person should approve the new wording.\n");
        }
        for c in &v.caveats {
            out.push_str(&format!("  Not proven: {c}.\n"));
        }
        for c in &v.cant_tell {
            out.push_str(&format!("  Can't tell (ignored): {c}\n"));
        }
    }
    let holding = views.iter().filter(|v| v.holds()).count();
    let counted = views.iter().filter(|v| v.state != "retired").count();
    out.push_str(&format!("\n{holding} of {counted} claims hold.\n"));
    out
}

/// The full readout of one record, for `vibecheck-proof show`.
pub fn render_record(r: &Record, v: &Verdict) -> String {
    let mut out = format!("{} — {}\n  {}\n", r.claim.id, r.outcome, r.claim.says);
    match v.strength {
        Some(s) => out.push_str(&format!(
            "Strength: {s} ({}), self-signed.\n",
            plain_strength(s)
        )),
        None => out.push_str("Strength: none. It does not count.\n"),
    }
    out.push_str(&format!(
        "Code: commit {} (tree {}), {} by {}.\n",
        short(&r.subject.commit),
        short(&r.subject.tree_hash),
        r.produced_at,
        r.produced_by.tool
    ));
    for w in &v.why_not {
        out.push_str(&format!("Why it does not hold: {w}\n"));
    }
    if let Ok(b) = serde_json::from_value::<ProofBody>(r.body.clone()) {
        out.push_str(&format!(
            "\nChecker: Verus {} ({}), strict mode {}, {} items verified, {} errors.\n",
            b.checker.version,
            short(&b.checker.commit),
            if b.checker.strict { "on" } else { "OFF" },
            b.checker.verified,
            b.checker.errors
        ));
        for f in &b.functions {
            out.push_str(&format!(
                "  {} {}\n",
                if f.proved { "proved:" } else { "NOT proved:" },
                f.name
            ));
        }
        out.push_str(&format!(
            "\nWhat was proved (statement {}):\n",
            short(&b.statement_sha256)
        ));
        for line in b.statement.lines() {
            out.push_str(&format!("    {line}\n"));
        }
        out.push_str("\nWhat it takes on trust:\n");
        for a in &b.assumed {
            out.push_str(&format!("  - {a}\n"));
        }
        if !b.unchecked.is_empty() {
            out.push_str("\nCode in the proved crate that Verus does not check:\n");
            for u in &b.unchecked {
                out.push_str(&format!("  - {u}\n"));
            }
        }
        out.push_str(&format!(
            "\nIt goes stale when any of these {} files change:\n",
            b.inputs.len()
        ));
        for i in &b.inputs {
            out.push_str(&format!("  {}\n", i.path));
        }
    }
    out.push_str("\nNot proven:\n");
    for n in &r.not_proven {
        out.push_str(&format!("  - {n}\n"));
    }
    out
}
