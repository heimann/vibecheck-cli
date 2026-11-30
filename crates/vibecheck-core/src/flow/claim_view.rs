//! Claim views for agents: which claims cover a file, and why one claim is
//! not shown. Both read `claims.toml` and the latest checked run; neither
//! is the claim graph, and neither ever says a claim holds.

use std::path::Path;

use serde_json::{json, Value};

use crate::bundle::{StepRecord, OLD_CASES_ONLY};
use crate::claims::{self, Claim, CLAIMS_FILE};
use crate::flow::evidence::{self, short, Context, Findings, Reach, Run, State};
use crate::flow::lookup::{self, lookup_json, resolve, Target};
use crate::flow::show::step_status;
use crate::flow::{internal, load_trust, stopped, Exit, Stop, EXIT_PASS};
use crate::limits::{EXPLAIN_TAIL_LINES, MAX_CLAIMS_BYTES};
use crate::screen::{screen, Style};
use crate::traits::World;

pub const COVERS_SCHEMA: &str = "vibecheck/covers/v1";
pub const CLAIM_EXPLAIN_SCHEMA: &str = "vibecheck/claim-explain/v1";

const NARROWED: &str =
    "that depends_on lists everything this claim depends on (the author narrowed it; their say-so)";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoversArgs {
    pub paths: Vec<String>,
    /// Read `claims.toml` from this commit instead of the files on disk.
    pub at: Option<String>,
    pub json: bool,
    pub style: Style,
}

pub fn run_covers(w: &World, args: &CoversArgs) -> Exit {
    match covers(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

fn read_claims(
    w: &World,
    cx: &Context,
    is_jj: bool,
    at: Option<&str>,
) -> Result<(String, Option<Vec<Claim>>), Stop> {
    let (from, bytes) = match at {
        Some(rev) => {
            let t = resolve(w, cx, is_jj, rev)?;
            let b = w
                .git
                .read_file_at(&cx.repo, &t.commit, CLAIMS_FILE, MAX_CLAIMS_BYTES)
                .map_err(internal)?;
            (format!("{CLAIMS_FILE} at {}", short(&t.commit)), b)
        }
        None => {
            let file = cx.repo.join(CLAIMS_FILE);
            let b = if w.fs.exists(&file).map_err(internal)? {
                Some(w.fs.read(&file, MAX_CLAIMS_BYTES).map_err(internal)?)
            } else {
                None
            };
            let from = if b.is_some() {
                format!("{CLAIMS_FILE} on disk")
            } else {
                format!("no {CLAIMS_FILE} on disk")
            };
            (from, b)
        }
    };
    let claims = match bytes {
        Some(b) => Some(claims::parse(&b).map_err(Stop::Usage)?),
        None => None,
    };
    Ok((from, claims))
}

fn open(w: &World) -> Result<(Context, bool), Stop> {
    let cwd = w.fs.current_dir().map_err(internal)?;
    let repo = w.git.repo_root(&cwd).map_err(Stop::Usage)?;
    let is_jj = w.fs.exists(&repo.join(".jj")).map_err(internal)?;
    let trust = load_trust(w, &[])?;
    Ok((evidence::context(w, &repo, trust), is_jj))
}

/// Paths relative to the repo root, as `depends_on` is written.
fn repo_path(cx: &Context, cwd: &Path, path: &str) -> String {
    let joined = cwd.join(path);
    let rel = joined.strip_prefix(&cx.repo).unwrap_or(Path::new(path));
    rel.to_string_lossy().trim_start_matches("./").to_string()
}

/// Which claims each path is covered by, and how: a `depends_on` pattern,
/// the whole tree by default, or as one of the claim's test files.
fn covers(w: &World, args: &CoversArgs) -> Result<Exit, Stop> {
    let (cx, is_jj) = open(w)?;
    let cwd = w.fs.current_dir().map_err(internal)?;
    let (from, claims) = read_claims(w, &cx, is_jj, args.at.as_deref())?;
    let claims = claims.unwrap_or_default();
    let mut files = Vec::new();
    for p in &args.paths {
        let path = repo_path(&cx, &cwd, p);
        let covering: Vec<Value> = claims
            .iter()
            .filter_map(|c| how_covered(c, &path).map(|how| claim_json(c, &how)))
            .collect();
        files.push(json!({"path": path, "claims": covering}));
    }
    let v = json!({
        "schema": COVERS_SCHEMA,
        "claims_file": from,
        "set_up": !claims.is_empty(),
        "files": files,
        "note": "which claims depend on each file, from their depends_on; whether a claim holds is not shown here",
    });
    if args.json {
        return Ok(Exit {
            code: EXIT_PASS,
            stdout: format!("{v}\n"),
        });
    }
    Ok(Exit {
        code: EXIT_PASS,
        stdout: screen(args.style, "COVERS", &covers_text(&v)),
    })
}

fn how_covered(c: &Claim, path: &str) -> Option<String> {
    if c.files().iter().any(|f| f == path) {
        return Some("its test file".into());
    }
    if !c.narrowed() {
        return Some("depends on the whole tree (the default)".into());
    }
    c.depends_on
        .iter()
        .find(|d| claims::path_matches(d, path))
        .map(|d| format!("depends_on {d:?}"))
}

fn claim_json(c: &Claim, how: &str) -> Value {
    let mut not_proven = Vec::new();
    if c.narrowed() {
        not_proven.push(NARROWED);
    }
    json!({
        "id": c.id,
        "says": c.says,
        "matched_by": how,
        "depends_on": c.depends_on,
        "depends_on_is_default": !c.narrowed(),
        "needs": c.needs,
        "required_strength": c.required_strength.as_str(),
        "test": c.test.as_ref().map(|t| json!({
            "run": t.run, "files": t.files, "fails_with": t.fails_with,
            "already_true": t.already_true,
        })),
        "not_proven": not_proven,
    })
}

fn covers_text(v: &Value) -> String {
    let mut out = format!("from {}\n", v["claims_file"].as_str().unwrap_or(""));
    if v["set_up"] == false {
        out.push_str("no claims, so no file is covered by any\n");
    }
    for f in v["files"].as_array().into_iter().flatten() {
        let claims = f["claims"].as_array().map_or(&[][..], Vec::as_slice);
        out.push_str(&format!(
            "{}: {} claim{}\n",
            f["path"].as_str().unwrap_or(""),
            claims.len(),
            if claims.len() == 1 { "" } else { "s" }
        ));
        for c in claims {
            out.push_str(&format!(
                "  {}  \"{}\"  ({})\n",
                c["id"].as_str().unwrap_or(""),
                c["says"].as_str().unwrap_or(""),
                c["matched_by"].as_str().unwrap_or("")
            ));
        }
    }
    out.push_str("Not shown here: whether any of these claims holds. Run `vibecheck explain <commit> --claim <id>`.\n");
    out
}

// ------------------------------------------------------------ one claim

/// One claim at one commit: its definition there, its runs in the latest
/// checked bundle of that exact code, and every reason it is not shown.
pub fn explain_claim(
    w: &World,
    cx: &Context,
    is_jj: bool,
    name: &str,
    id: &str,
    json_out: bool,
    style: Style,
) -> Result<Exit, Stop> {
    let target = resolve(w, cx, is_jj, name)?;
    let (_, claims) = read_claims(w, cx, is_jj, Some(&target.commit))?;
    let claim = claims
        .as_ref()
        .and_then(|cs| cs.iter().find(|c| c.id == id))
        .cloned();
    let f = evidence::gather(w, cx, &target.commit, Reach::Fetch)?;
    let runs = claim_runs(f.latest(), id);
    let mut reasons = definition_reasons(claim.as_ref(), claims.is_some(), id);
    reasons.extend(run_reasons(w, cx, &f, runs.as_ref()));
    // A kept claim that passes is checked again; it was shown when added.
    let says = match (&runs, reasons.is_empty()) {
        (Some(r), true) if r.role == "new" => "shown",
        (Some(r), true) if r.old_cases_only => OLD_CASES_ONLY,
        (Some(_), true) => "checked",
        _ => "not shown",
    };
    let v = claim_explain_json(&target, &f, claim.as_ref(), runs.as_ref(), &reasons, says);
    let code = if reasons.is_empty() { EXIT_PASS } else { 1 };
    if json_out {
        return Ok(Exit {
            code,
            stdout: format!("{v}\n"),
        });
    }
    Ok(Exit {
        code,
        stdout: screen(
            style,
            "CLAIM",
            &claim_text(&target, id, claim.as_ref(), &reasons, says, &f),
        ),
    })
}

/// A claim's steps in one run: `before` only when it was new then.
struct ClaimRuns<'a> {
    run: &'a Run,
    role: &'static str,
    before: Option<&'a StepRecord>,
    matched_line: Option<String>,
    fails_with: Option<String>,
    after: &'a StepRecord,
    changes: Vec<String>,
    old_cases_only: bool,
}

fn claim_runs<'a>(latest: Option<&'a Run>, id: &str) -> Option<ClaimRuns<'a>> {
    let run = latest?;
    let c = run.bundle.claims.as_ref()?;
    if let Some(n) = c.new.iter().find(|n| n.id == id) {
        return Some(ClaimRuns {
            run,
            role: "new",
            before: Some(&n.before),
            matched_line: n.matched_line.clone(),
            fails_with: Some(n.fails_with.clone()),
            after: &n.after,
            changes: Vec::new(),
            old_cases_only: false,
        });
    }
    c.kept.iter().find(|k| k.id == id).map(|k| ClaimRuns {
        old_cases_only: k.old_cases_only(c),
        run,
        role: if k.added {
            "added_already_true"
        } else {
            "kept"
        },
        before: None,
        matched_line: None,
        fails_with: None,
        after: &k.after,
        changes: k.changes.clone(),
    })
}

struct Why {
    kind: &'static str,
    says: String,
    tail: Vec<String>,
}

fn why(kind: &'static str, says: String) -> Why {
    Why {
        kind,
        says,
        tail: Vec::new(),
    }
}

fn definition_reasons(claim: Option<&Claim>, set_up: bool, id: &str) -> Vec<Why> {
    let Some(c) = claim else {
        let says = if set_up {
            format!("there is no claim {id:?} in {CLAIMS_FILE} at this commit")
        } else {
            format!("there is no {CLAIMS_FILE} at this commit")
        };
        return vec![why("no_such_claim", says)];
    };
    match &c.test {
        None => vec![why(
            "no_test",
            "it has no [claim.test], so nothing in the agent's own run checks it".into(),
        )],
        Some(t) if t.already_true && t.fails_with.is_none() => vec![why(
            "already_true",
            "it is marked already_true, so its test never ran on the old code: at most checked, never shown".into(),
        )],
        Some(t) if t.already_true => vec![why(
            "already_true",
            "it is marked already_true, so it is shown only by a change that edits its test and touches its code, when the edited test fails on the old code with its fails_with".into(),
        )],
        Some(_) => Vec::new(),
    }
}

fn why_json(v: &Value) -> Why {
    let kind = match v["kind"].as_str() {
        Some("base_is_the_change") => "base_is_the_change",
        _ => "base_setup_failed",
    };
    why(kind, v["says"].as_str().unwrap_or("").to_string())
}

fn ok(s: &StepRecord) -> bool {
    s.exit_code == Some(0) && !s.timed_out && !s.log_limit_exceeded
}

fn run_reasons(w: &World, cx: &Context, f: &Findings, runs: Option<&ClaimRuns>) -> Vec<Why> {
    let state = f.state();
    if state == State::CantTell {
        return vec![why(
            "cant_tell",
            "evidence for this code fails its own checks; run `vibecheck explain <commit>`".into(),
        )];
    }
    let Some(r) = runs else {
        let says = match f.latest() {
            None => format!("no checked run of this exact code ({})", state.headline()),
            Some(_) => "the latest checked run of this code did not run this claim (it was not new or kept with a test then)".into(),
        };
        return vec![why("not_run", says)];
    };
    let mut out: Vec<Why> = lookup::base_warnings(&r.run.bundle)
        .into_iter()
        .map(|w| why_json(&w.json))
        .collect();
    if let Some(before) = r.before {
        out.extend(before_reasons(w, cx, r, before));
    }
    if !ok(r.after) {
        let mut x = why(
            "failed_on_new_code",
            format!("its test failed on the new code ({})", step_status(r.after)),
        );
        x.tail = tail(w, cx, r.run, &r.after.log_path);
        out.push(x);
    }
    for c in &r.changes {
        out.push(why(
            "definition_changed",
            format!("changed in this change, for a person to look at: {c}"),
        ));
    }
    out
}

/// A new claim is shown only if its test failed on the old code by itself,
/// in time, the way an assertion does (the log holds `fails_with`).
fn before_reasons(w: &World, cx: &Context, r: &ClaimRuns, before: &StepRecord) -> Vec<Why> {
    let fails_with = r.fails_with.clone().unwrap_or_default();
    let says = if ok(before) {
        "its test passed on the old code, so it does not show this change".to_string()
    } else if before.timed_out || before.exit_code.is_none() {
        format!(
            "its test did not fail by itself on the old code ({})",
            step_status(before)
        )
    } else if r.matched_line.is_none() {
        format!("its test failed on the old code, but not with {fails_with:?}: a crash or a missing import is not the change")
    } else if r
        .run
        .bundle
        .claims
        .as_ref()
        .is_some_and(|c| !c.base_unchanged)
    {
        "a step changed tracked files in the old-code copy, so the old-code run did not see the old code".to_string()
    } else {
        return Vec::new();
    };
    let mut x = why("not_shown_on_old_code", says);
    x.tail = tail(w, cx, r.run, &before.log_path);
    vec![x]
}

fn tail(w: &World, cx: &Context, run: &Run, log_path: &str) -> Vec<String> {
    let bytes = match evidence::read_log(w, cx, &run.loc, log_path) {
        Ok(b) => b,
        Err(e) => return vec![format!("(log unreadable: {e})")],
    };
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(EXPLAIN_TAIL_LINES)..]
        .iter()
        .map(|l| l.chars().take(400).collect())
        .collect()
}

fn step_json(s: &StepRecord) -> Value {
    json!({"status": step_status(s), "exit_code": s.exit_code, "timed_out": s.timed_out,
           "duration_ms": s.duration_ms, "command": s.command, "log_path": s.log_path})
}

fn claim_explain_json(
    t: &Target,
    f: &Findings,
    claim: Option<&Claim>,
    runs: Option<&ClaimRuns>,
    reasons: &[Why],
    says: &str,
) -> Value {
    let lookup = lookup_json(t, f, &[]);
    let mut not_proven = vec![
        "that the claim's test checks what its sentence says (the same agent may have written both)".to_string(),
    ];
    if claim.is_some_and(Claim::narrowed) {
        not_proven.push(NARROWED.to_string());
    }
    not_proven.extend(
        lookup["not_proven"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v.as_str().map(str::to_string)),
    );
    json!({
        "schema": CLAIM_EXPLAIN_SCHEMA,
        "commit": t.commit,
        "tree_hash": f.tree,
        "run_state": lookup["state"],
        "claim": claim.map(|c| claim_json(c, "asked for")),
        "latest_run_says": says,
        "latest_run": runs.map(|r| json!({
            "role": r.role,
            "before": r.before.map(step_json),
            "matched_line": r.matched_line,
            "fails_with": r.fails_with,
            "after": step_json(r.after),
            "source": r.run.source,
            "signer_trust": lookup["latest"]["signer"]["trust"],
        })),
        "reasons": reasons.iter().map(|r| json!({"kind": r.kind, "says": r.says, "tail": r.tail})).collect::<Vec<_>>(),
        "not_proven": not_proven,
        "note": "from the latest checked run of this exact code, not the claim graph",
    })
}

fn claim_text(
    t: &Target,
    id: &str,
    claim: Option<&Claim>,
    reasons: &[Why],
    says: &str,
    f: &Findings,
) -> String {
    let mut out = format!("claim {id} at {}\n", short(&t.commit));
    if let Some(c) = claim {
        out.push_str(&format!("  says: \"{}\"\n", c.says));
    }
    match says {
        "shown" => out.push_str("SHOWN by the latest checked run: its test failed on the old code as an assertion and passes on this code\n"),
        OLD_CASES_ONLY => out.push_str("HOLDS FOR OLD CASES ONLY in the latest checked run: its test passes, but the change touched code it depends on, so this is not proof the change keeps it\n"),
        "checked" => out.push_str("CHECKED by the latest checked run: its test passes on this code (it was shown, if ever, when it was added)\n"),
        _ => out.push_str("NOT SHOWN by the latest checked run of this code:\n"),
    }
    for r in reasons {
        out.push_str(&format!("- {}\n", r.says));
        for l in &r.tail {
            out.push_str(&format!("  | {l}\n"));
        }
    }
    out.push_str("Not proven: that the claim's test checks what its sentence says");
    if claim.is_some_and(Claim::narrowed) {
        out.push_str(&format!(" · {NARROWED}"));
    }
    if f.latest().is_none() {
        out.push_str(" · anything else: no checked run of this code");
    }
    out.push('\n');
    out
}
