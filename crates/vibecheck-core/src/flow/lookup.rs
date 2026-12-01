//! The simple commands: `vibecheck` checks what you are on, `vibecheck <name>`
//! says what is known about a commit, jj change or branch, and `explain`,
//! `logs` and `history` dig deeper. Every view re-checks the evidence itself
//! (see `evidence`), so a lookup can never say proven because a record says so.

use std::path::Path;

use serde_json::{json, Value};

use crate::bundle::{Attestation, StepRecord, Verdict};
use crate::flow::claim_view;
use crate::flow::evidence::{self, short, Context, Findings, Reach, Run, State};
use crate::flow::show::{claims_text, headline, not_proven, step_status};
use crate::flow::verify::{self, VerifyArgs};
use crate::flow::{internal, load_trust, stopped, Exit, Stop, EXIT_PASS};
use crate::keys::Signer;
use crate::limits::{EXPLAIN_TAIL_LINES, MAX_EARLIER_VERSIONS, MAX_HISTORY_COMMITS};
use crate::screen::{screen, Style};
use crate::time::rfc3339_utc;
use crate::traits::{CommitInfo, JjCommit, World};

pub const LOOKUP_SCHEMA: &str = "vibecheck/lookup/v1";
pub const EXPLAIN_SCHEMA: &str = "vibecheck/explain/v1";
pub const HISTORY_SCHEMA: &str = "vibecheck/history/v1";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LookupArgs {
    pub name: String,
    /// The branch a branch view compares against.
    pub base: String,
    pub json: bool,
    pub offline: bool,
    /// `explain` only: dig into one claim instead of the whole run.
    pub claim: Option<String>,
    /// Also ask this ledger whether it countersigned the run that proves
    /// this code; only a checked receipt under a pinned key counts.
    pub ledger: Option<String>,
    /// With `ledger`: the receipt must name this team as its sender.
    pub ledger_team: Option<String>,
    /// `show <commit> --markdown`: the latest run as a block for a PR.
    pub markdown: bool,
    pub style: Style,
}

/// A proven run the ledger did not countersign (with `--ledger`).
pub const EXIT_NOT_COUNTERSIGNED: i32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckArgs {
    pub verify: VerifyArgs,
    /// `--base` was given, so it is used as is.
    pub base_given: bool,
    pub rerun: bool,
    pub json: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogsArgs {
    pub name: String,
    pub check: String,
    pub tail: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryArgs {
    pub branch: String,
    /// `YYYY-MM-DD`, UTC, by commit time.
    pub since: Option<String>,
    pub limit: usize,
    pub json: bool,
    pub offline: bool,
    pub style: Style,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Commit,
    Branch(String),
    JjChange,
}

/// What a name turned out to be.
#[derive(Debug, Clone)]
pub struct Target {
    pub asked: String,
    pub kind: Kind,
    pub commit: String,
    pub info: CommitInfo,
    pub jj: Option<JjCommit>,
}

/// The repo, whether it is a jj repo, and who is trusted. In a jj repo the
/// working copy is recorded first, so `@` is what is on disk.
pub fn open(w: &World) -> Result<(Context, bool), Stop> {
    let cwd = w.fs.current_dir().map_err(internal)?;
    let repo = w.git.repo_root(&cwd).map_err(Stop::Usage)?;
    let is_jj = w.fs.exists(&repo.join(".jj")).map_err(internal)?;
    if is_jj {
        w.jj.snapshot(&repo).map_err(Stop::Dirty)?;
    }
    let trust = load_trust(w, &[])?;
    Ok((evidence::context(w, &repo, trust), is_jj))
}

fn looks_like_commit_id(name: &str) -> bool {
    name.len() >= 4 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn branch_commit(w: &World, repo: &Path, name: &str) -> Result<Option<String>, Stop> {
    for full in [format!("refs/heads/{name}"), format!("refs/remotes/{name}")] {
        if let Some(c) = w.git.resolve_commit(repo, &full).map_err(internal)? {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

/// A branch wins over a commit only when the name cannot be both; a name
/// that fits two things is refused, never guessed.
pub fn resolve(w: &World, cx: &Context, is_jj: bool, name: &str) -> Result<Target, Stop> {
    let repo = &cx.repo;
    let (kind, commit, jj) = if let Some(c) = branch_commit(w, repo, name)? {
        if looks_like_commit_id(name) {
            return Err(Stop::Usage(format!(
                "{name:?} is a branch and could be a commit id; say refs/heads/{name} or give more of the commit id"
            )));
        }
        (Kind::Branch(name.to_string()), c, None)
    } else if let Some(j) = jj_resolve(w, repo, is_jj, name)? {
        let kind = if j.commit.starts_with(name) {
            Kind::Commit
        } else {
            Kind::JjChange
        };
        (kind, j.commit.clone(), Some(j))
    } else if let Some(c) = w.git.resolve_commit(repo, name).map_err(internal)? {
        (Kind::Commit, c, None)
    } else {
        return Err(Stop::Usage(format!(
            "no commit{} called {name:?} here",
            if is_jj {
                ", branch or jj change"
            } else {
                " or branch"
            }
        )));
    };
    let info = w.git.commit_info(repo, &commit).map_err(internal)?;
    Ok(Target {
        asked: name.to_string(),
        kind,
        commit,
        info,
        jj,
    })
}

/// In a jj repo jj names first, because git reads `@` as HEAD, which jj
/// keeps at the working copy's parent.
fn jj_resolve(w: &World, repo: &Path, is_jj: bool, name: &str) -> Result<Option<JjCommit>, Stop> {
    if !is_jj {
        return Ok(None);
    }
    w.jj.resolve(repo, name).map_err(Stop::Usage)
}

// ---------------------------------------------------------------- lookup

pub fn run_lookup(w: &World, args: &LookupArgs) -> Exit {
    match lookup(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

fn reach(offline: bool) -> Reach {
    if offline {
        Reach::Local
    } else {
        Reach::Fetch
    }
}

/// `show <commit> --markdown`: the latest run as a block for a PR.
fn markdown_block(name: &str, target: &Target, f: &Findings) -> Result<Exit, Stop> {
    let Some(run) = f.latest() else {
        return Err(Stop::Usage(format!(
            "no run of {name} to show; run vibecheck on it first"
        )));
    };
    let signature = crate::flow::show::signer_text(run.signer);
    let check_it = format!("vibecheck {}", short(&target.commit));
    Ok(Exit {
        code: f.state().code(),
        stdout: crate::flow::show::markdown(&run.bundle, signature, &check_it),
    })
}

fn lookup(w: &World, args: &LookupArgs) -> Result<Exit, Stop> {
    let (cx, is_jj) = open(w)?;
    let target = resolve(w, &cx, is_jj, &args.name)?;
    let f = evidence::gather(w, &cx, &target.commit, reach(args.offline))?;
    if args.markdown {
        return markdown_block(&args.name, &target, &f);
    }
    let earlier = earlier_versions(w, &cx, &target, &f)?;
    let branch = match &target.kind {
        Kind::Branch(name) => Some(branch_view(w, &cx, name, &args.base, &target, &f)?),
        _ => None,
    };
    // Only a run that is proven here is worth asking about; anything else
    // already exits non-zero.
    let answer = match (&args.ledger, f.state(), f.latest()) {
        (Some(url), State::Proven, Some(run)) => Some(crate::flow::confirm::confirm(
            w,
            url,
            args.ledger_team.as_deref(),
            run,
        )?),
        _ => None,
    };
    let refused = answer.as_ref().is_some_and(|a| !a.countersigned);
    let code = if refused {
        EXIT_NOT_COUNTERSIGNED
    } else {
        f.state().code()
    };
    if args.json {
        let mut v = lookup_json(&target, &f, &earlier);
        if let Some(b) = &branch {
            v["branch"] = b.json.clone();
        }
        if let Some(a) = &answer {
            v["ledger"] = a.json.clone();
            v["exit_code"] = json!(code);
        }
        return Ok(json_exit(code, &v));
    }
    let mut out = String::new();
    if let Some(b) = &branch {
        out.push_str(&b.header);
    }
    // The commit asked about comes first; when only vibecheck's own commits
    // (records, receipts) sit on the change, the next line names its code.
    let same = code_target(w, &cx, &target, &f)?;
    let mut text = lookup_text(&target, &f, &earlier);
    if same.commit != target.commit {
        // The commit asked about only adds vibecheck's records (a proof or a
        // review), so its message and author are not the change's: name it
        // as that, then the person's change, and point "Why:" at the change.
        let at = text.find('\n').map_or(text.len(), |i| i + 1);
        let rest = text.split_off(at).replace(
            &format!("vibecheck explain {}", short(&target.commit)),
            &format!("vibecheck explain {}", short(&same.commit)),
        );
        let subject: String = same.info.subject.chars().take(60).collect();
        text = format!(
            "{} vibecheck's own commit (records only), on top of the change:\n  same code as {} \"{subject}\"  by {}, {} (only .vibecheck/ differs)\n{rest}",
            short(&target.commit),
            short(&same.commit),
            same.info.author,
            when(same.info.committed_unix)
        );
    }
    out.push_str(&text);
    if let Some(a) = &answer {
        let mark = if a.countersigned { "[+]" } else { "[X]" };
        out.push_str(&format!("{mark} {}\n", a.line));
    }
    if let Some(b) = &branch {
        out.push_str(&b.footer);
    }
    Ok(Exit {
        code,
        stdout: screen(args.style, &out),
    })
}

fn json_exit(code: i32, v: &Value) -> Exit {
    Exit {
        code,
        stdout: format!("{v}\n"),
    }
}

/// For a jj change with no run on this exact code: its earlier versions'
/// states, newest first, so "2 runs on an earlier version" is visible but
/// never counted.
fn earlier_versions(
    w: &World,
    cx: &Context,
    target: &Target,
    f: &Findings,
) -> Result<Vec<(String, State)>, Stop> {
    let Some(j) = &target.jj else {
        return Ok(Vec::new());
    };
    if f.state() != State::NotRun {
        return Ok(Vec::new());
    }
    let versions =
        w.jj.earlier_versions(&cx.repo, &j.change_id, MAX_EARLIER_VERSIONS)
            .map_err(internal)?;
    let mut out = Vec::new();
    for c in versions {
        let state = evidence::gather(w, cx, &c, Reach::Local)?.state();
        if state != State::NotRun {
            out.push((c, state));
        }
    }
    Ok(out)
}

fn when(unix_secs: u64) -> String {
    rfc3339_utc(unix_secs.saturating_mul(1000)).map_or_else(
        || "?".into(),
        |t| format!("{} {} UTC", &t[..10], &t[11..16]),
    )
}

fn when_rfc(t: &str) -> String {
    match (t.get(..10), t.get(11..16)) {
        (Some(d), Some(h)) => format!("{d} {h} UTC"),
        _ => t.to_string(),
    }
}

fn seconds(ms: u64) -> String {
    let s = ms / 1000;
    if s >= 60 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{}.{}s", s, (ms % 1000) / 100)
    }
}

fn signer_words(s: Signer) -> &'static str {
    match s {
        Signer::Own => "this machine's own key",
        Signer::Listed => "a key in your trusted keys",
        Signer::Unvouched => "a key not in your trusted keys",
    }
}

fn signer_str(s: Signer) -> &'static str {
    match s {
        Signer::Own => "own",
        Signer::Listed => "listed",
        Signer::Unvouched => "unvouched",
    }
}

fn step_ok(s: &StepRecord) -> bool {
    s.exit_code == Some(0) && !s.timed_out && !s.log_limit_exceeded
}

/// The steps that made a run fail: every setup step and required check
/// that did not exit 0 by itself in time.
fn failing(b: &Attestation) -> Vec<&StepRecord> {
    b.setup
        .iter()
        .chain(&b.checks)
        .filter(|s| s.required && !step_ok(s))
        .collect()
}

fn required_counts(b: &Attestation) -> (usize, usize) {
    let req: Vec<&StepRecord> = b.checks.iter().filter(|s| s.required).collect();
    (req.iter().filter(|s| step_ok(s)).count(), req.len())
}

fn duration_ms(b: &Attestation) -> u64 {
    b.setup.iter().chain(&b.checks).map(|s| s.duration_ms).sum()
}

/// The bundle's own limits, or the general ones when there is no run.
pub fn not_proven_lines(latest: Option<&Run>) -> Vec<String> {
    match latest {
        Some(run) => not_proven(&run.bundle)
            .lines()
            .filter_map(|l| l.strip_prefix("  - "))
            .map(str::to_string)
            .collect(),
        None => vec![
            "anything: no checked run of this exact code was found".to_string(),
            "that a run made on another machine and not pushed does not exist".to_string(),
        ],
    }
}

fn first_line(t: &Target) -> String {
    let subject: String = t.info.subject.chars().take(60).collect();
    let mut line = format!(
        "{} \"{subject}\"  by {}, {}\n",
        short(&t.commit),
        t.info.author,
        when(t.info.committed_unix)
    );
    if let Some(j) = &t.jj {
        line.push_str(&format!("  jj change {}", short(&j.change_id)));
        if j.empty {
            line.push_str(", empty");
        }
        if j.conflict {
            line.push_str(", HAS UNRESOLVED CONFLICTS");
        }
        line.push('\n');
    }
    line
}

fn plural(n: u64, one: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {one}s")
    }
}

/// A passing run whose claims hold only for their old cases is not proof
/// about the change, and the lookup says so right under its state.
fn old_cases_line(f: &Findings) -> String {
    let Some(c) = f.latest().and_then(|r| r.bundle.claims.as_ref()) else {
        return String::new();
    };
    let old = c.old_cases_only();
    match old.len() {
        0 => String::new(),
        1 => format!(
            "[!] NOT PROVEN FOR THIS CHANGE: 1 claim holds only for its old cases; the change \
             touched code it depends on: {}\n",
            old[0]
        ),
        n => format!(
            "[!] NOT PROVEN FOR THIS CHANGE: {n} claims hold only for their old cases; the change \
             touched code they depend on: {}\n",
            crate::flow::show::first_few(&old)
        ),
    }
}

pub fn lookup_text(t: &Target, f: &Findings, earlier: &[(String, State)]) -> String {
    let mut out = first_line(t);
    let state = f.state();
    out.push_str(&format!(
        "{} {}: {}\n",
        state.marker(),
        state.headline(),
        meaning(state)
    ));
    out.push_str(&old_cases_line(f));
    if let Some(run) = f.latest() {
        if state == State::CantTell {
            out.push_str(&format!(
                "  a copy that does check out says it {}ed; it does not count while another copy fails:\n",
                run.bundle.result.as_str()
            ));
        }
        out.push_str(&run_lines(run));
    }
    out.push_str(&history_line(f));
    if let Some(run) = f.latest() {
        for r in base_warnings(&run.bundle) {
            out.push_str(&format!("  warning: {}", r.text.trim_start_matches("- ")));
        }
    }
    for p in &f.cant_tell {
        out.push_str(&format!("  can't tell: {}: {}\n", p.source, p.why));
    }
    if state == State::Recorded {
        for r in &f.records {
            out.push_str(&format!(
                "  record: {} at {} ({}), nothing behind it was checked\n",
                r.result,
                when_rfc(&r.finished_at),
                r.source
            ));
        }
    }
    for (c, s) in earlier {
        out.push_str(&format!(
            "  earlier version {} of this change: {} (does not count for this code)\n",
            short(c),
            s.headline()
        ));
    }
    for p in &f.ignored {
        out.push_str(&format!("  set aside: {}: {}\n", p.source, p.why));
    }
    for n in &f.notes {
        out.push_str(&format!("  note: {n}\n"));
    }
    out.push_str(&next_line(state, t));
    match f.latest() {
        Some(run) => out.push_str(&crate::flow::show::not_proven_here(&run.bundle)),
        None => {
            out.push_str("Not proven:\n");
            for l in not_proven_lines(None) {
                out.push_str(&format!("  - {l}\n"));
            }
        }
    }
    out
}

fn meaning(state: State) -> &'static str {
    match state {
        State::Proven => "the latest run of this code passed, and its record checks out here",
        State::Failed => "the latest run on this code failed",
        State::Recorded => {
            "a short record exists, but the full results aren't here, so nothing was checked"
        }
        State::NotRun => "no run on this exact code",
        State::CantTell => "evidence for this code exists but fails its own checks",
    }
}

/// Who ran it: the signed session the bundle carries, checked only under a
/// trusted team server key, else the agent's own word, else nothing. The
/// session's id is in `--json`.
fn run_by(run: &Run) -> String {
    let b = &run.bundle;
    match (&run.session, &b.agent.session) {
        (Some(s), _) => {
            let who = match (s.kind.as_str(), &s.account) {
                ("agent", Some(a)) => format!("an agent for @{a} on team {}", s.team),
                ("agent", None) => format!("an agent on team {}", s.team),
                (_, Some(a)) => format!("@{a} on team {}", s.team),
                (_, None) => format!("someone on team {}", s.team),
            };
            if s.checked {
                who
            } else {
                format!(
                    "{who} (NOT checked: team server {}'s key is not trusted here)",
                    s.team
                )
            }
        }
        (None, Some(s)) => format!("agent session {s} (says so itself)"),
        (None, None) => String::new(),
    }
}

fn run_lines(run: &Run) -> String {
    let b = &run.bundle;
    let (ok, total) = required_counts(b);
    let skipped = if b.skipped.is_empty() {
        String::new()
    } else {
        format!(
            " ({} skipped, none of their files changed)",
            b.skipped.len()
        )
    };
    let mut out = format!(
        "  {ok} of {total} required checks passed{skipped} · {} of check time · finished {}\n",
        seconds(duration_ms(b)),
        when_rfc(&b.finished_at)
    );
    for s in failing(b) {
        out.push_str(&format!("  failed: {} ({})\n", s.id, step_status(s)));
    }
    out.push_str(&claims_text(b, &[]));
    let c = &b.change;
    out.push_str(&format!(
        "  change:  {} file{}, +{} -{} against {} · {}\n",
        c.files_changed,
        if c.files_changed == 1 { "" } else { "s" },
        c.insertions,
        c.deletions,
        short(&b.subject.base_commit),
        if c.config_changed {
            "vibecheck.toml CHANGED, review it"
        } else {
            "check list unchanged"
        }
    ));
    // The key's id only matters when it is not this machine's own.
    let key = match run.signer {
        Signer::Own => String::new(),
        _ => format!(" ({})", short(&b.signature.key_id)),
    };
    let signed = format!("signed with {}{key}", signer_words(run.signer));
    match run_by(run) {
        who if who.is_empty() => out.push_str(&format!("  {signed}\n")),
        who => out.push_str(&format!("  run by:  {who} · {signed}\n")),
    }
    if !b.environment.tools.is_empty() {
        let seen: Vec<String> = b
            .environment
            .tools
            .iter()
            .map(|(name, version)| {
                let bare = name.trim_end_matches(|c: char| c.is_ascii_digit());
                if version.to_ascii_lowercase().starts_with(bare) {
                    version.clone()
                } else {
                    format!("{name} {version}")
                }
            })
            .collect();
        out.push_str(&format!(
            "  tools:   {} (seen running in the checks)\n",
            seen.join(" · ")
        ));
    }
    // Where it was found matters when it is not this checkout's own copy;
    // a failed run's logs are one `vibecheck logs` away, so no path here.
    if !run.source.ends_with("in this checkout") {
        out.push_str(&format!("  found in: {}\n", run.source));
    }
    out
}

fn history_line(f: &Findings) -> String {
    if f.runs.len() < 2 {
        return String::new();
    }
    let results: Vec<&str> = f
        .runs
        .iter()
        .map(|r| match r.bundle.result {
            Verdict::Pass => "passed",
            Verdict::Fail => "failed",
        })
        .collect();
    let why = match f.disagreement() {
        Some(d) => format!(". {}", disagreement_text(&d)),
        None => String::new(),
    };
    format!(
        "  history: {} runs on this exact code: {}{why}\n",
        f.runs.len(),
        results.join(", ")
    )
}

/// How the runs on this code disagree, in one sentence.
fn disagreement_text(d: &evidence::Disagreement) -> String {
    match d {
        evidence::Disagreement::Checks(ids) => format!(
            "They disagree on {}, so a check may be flaky; the latest run decides",
            ids.join(", ")
        ),
        evidence::Disagreement::ClaimRule(runs) => {
            let gave: Vec<String> = runs
                .iter()
                .map(|(result, at, reason)| {
                    let result = match result {
                        Verdict::Pass => "passed",
                        Verdict::Fail => "failed",
                    };
                    match reason {
                        Some(r) => format!("the run that {result} at {at} gave the reason {r:?}"),
                        None => format!("the run that {result} at {at} gave no reason"),
                    }
                })
                .collect();
            format!(
                "Every check and claim test got the same result in each; they differ only in the claim rule: {}",
                gave.join("; ")
            )
        }
    }
}

fn next_line(state: State, t: &Target) -> String {
    let c = short(&t.commit);
    match state {
        State::Proven => String::new(),
        State::Failed => format!("Why: vibecheck explain {c}\n"),
        State::CantTell => format!("Why: vibecheck explain {c}; re-run with: vibecheck --rerun\n"),
        State::Recorded | State::NotRun => "Check it here with: vibecheck\n".to_string(),
    }
}

fn run_json(run: &Run) -> Value {
    let b = &run.bundle;
    let (ok, total) = required_counts(b);
    let failed: Vec<Value> = failing(b)
        .iter()
        .map(|s| json!({"id": s.id, "status": step_status(s), "log_path": s.log_path}))
        .collect();
    json!({
        "result": b.result.as_str(),
        "headline": headline(b),
        "old_cases_only": b.claims.as_ref().map(|c| c.old_cases_only()).unwrap_or_default(),
        "claims": b.claims,
        "started_at": b.started_at,
        "finished_at": b.finished_at,
        "check_time_ms": duration_ms(b),
        "required_passed": ok,
        "required_total": total,
        "failed": failed,
        "base_commit": b.subject.base_commit,
        "change": {
            "files_changed": b.change.files_changed,
            "insertions": b.change.insertions,
            "deletions": b.change.deletions,
            "config_changed": b.change.config_changed,
        },
        "session": {"value": b.agent.session, "self_reported": true},
        "signed_session": run.session.as_ref().map(|s| json!({
            "session_id": s.id, "kind": s.kind, "team": s.team,
            "account": s.account, "checked": s.checked,
        })),
        "signer": {"key_id": b.signature.key_id, "trust": signer_str(run.signer)},
        "vibecheck_version": b.environment.vibecheck_version,
        "platform": b.environment.platform,
        "tools": b.environment.tools,
        "source": run.source,
        "logs": log_names(b),
    })
}

pub fn lookup_json(t: &Target, f: &Findings, earlier: &[(String, State)]) -> Value {
    let state = f.state();
    let problems = |ps: &[evidence::Problem]| -> Vec<Value> {
        ps.iter()
            .map(|p| json!({"source": p.source, "why": p.why}))
            .collect()
    };
    json!({
        "schema": LOOKUP_SCHEMA,
        "asked": t.asked,
        "resolved_as": match t.kind {
            Kind::Commit => "commit",
            Kind::Branch(_) => "branch",
            Kind::JjChange => "jj_change",
        },
        "commit": t.commit,
        "tree_hash": f.tree,
        "subject": t.info.subject,
        "author": {"name": t.info.author, "self_reported": true},
        "committed_at": rfc3339_utc(t.info.committed_unix.saturating_mul(1000)),
        "jj": t.jj.as_ref().map(|j| json!({
            "change_id": j.change_id, "empty": j.empty, "conflict": j.conflict,
        })),
        "state": state.as_str(),
        "headline": state.headline(),
        "meaning": meaning(state),
        "exit_code": state.code(),
        "latest": f.latest().map(run_json),
        "runs": f.runs.iter().map(|r| json!({
            "result": r.bundle.result.as_str(),
            "finished_at": r.bundle.finished_at,
            "source": r.source,
        })).collect::<Vec<_>>(),
        "flaky": f.flaky(),
        "records": f.records.iter().map(|r| json!({
            "result": r.result, "finished_at": r.finished_at,
            "session": r.session, "source": r.source, "checked": false,
        })).collect::<Vec<_>>(),
        "cant_tell": problems(&f.cant_tell),
        "set_aside": problems(&f.ignored),
        "same_code_as": f.same_code,
        "earlier_versions": earlier.iter().map(|(c, s)| json!({
            "commit": c, "state": s.as_str(), "counts": false,
        })).collect::<Vec<_>>(),
        "notes": f.notes,
        "warnings": f.latest().map(|r| base_warnings(&r.bundle).into_iter().map(|w| w.json).collect::<Vec<_>>()).unwrap_or_default(),
        "not_proven": not_proven_lines(f.latest()),
    })
}

// ---------------------------------------------------------------- branch

struct BranchView {
    header: String,
    footer: String,
    json: Value,
}

/// A branch's state is its tip's, never "some commit on it passed". Main
/// moving on is a heads-up only.
fn branch_view(
    w: &World,
    cx: &Context,
    name: &str,
    base: &str,
    tip: &Target,
    f: &Findings,
) -> Result<BranchView, Stop> {
    let repo = &cx.repo;
    let base_tip = w
        .git
        .resolve_commit(repo, base)
        .map_err(internal)?
        .ok_or_else(|| Stop::Usage(format!("--base {base:?} names no commit")))?;
    let merge_base = w
        .git
        .merge_base(repo, &base_tip, &tip.commit)
        .map_err(internal)?;
    let ahead = match &merge_base {
        Some(mb) => Some(
            w.git
                .rev_list_count(repo, mb, &tip.commit)
                .map_err(internal)?,
        ),
        None => None,
    };
    // How far the base moved since the latest run's merge-base.
    let since = f.latest().map(|r| r.bundle.subject.base_commit.clone());
    let moved = match since.or(merge_base.clone()) {
        Some(from) => w.git.rev_list_count(repo, &from, &base_tip).ok(),
        None => None,
    };
    let earlier = earlier_on_branch(w, cx, tip, merge_base.as_deref())?;
    let mut header = format!("branch {name} -> tip {}", short(&tip.commit));
    if let Some(n) = ahead {
        header.push_str(&format!(", {} ahead of {base}", plural(n, "commit")));
    }
    header.push('\n');
    let footer = branch_footer(base, moved, f.latest().is_some(), &earlier);
    let json = json!({
        "name": name,
        "base": base,
        "base_tip": base_tip,
        "merge_base": merge_base,
        "ahead": ahead,
        "base_moved_since_checked": moved,
        "merged_result_checked": false,
        "earlier": earlier.iter().map(|(c, s)| json!({
            "commit": c.id, "subject": c.subject, "state": s.as_str(),
        })).collect::<Vec<_>>(),
        "only_tip_counts": true,
    });
    Ok(BranchView {
        header,
        footer,
        json,
    })
}

fn branch_footer(
    base: &str,
    moved: Option<u64>,
    checked: bool,
    earlier: &[(CommitInfo, State)],
) -> String {
    let mut out = String::new();
    match moved {
        Some(n) if n > 0 && checked => out.push_str(&format!(
            "Heads up: {base} has moved {} since this was checked. The merged result has not been checked.\n",
            plural(n, "commit")
        )),
        Some(n) if n > 0 => out.push_str(&format!(
            "Heads up: {base} has {} this branch does not have.\n",
            plural(n, "commit")
        )),
        _ => {}
    }
    if !earlier.is_empty() {
        let proven = earlier.iter().filter(|(_, s)| *s == State::Proven).count();
        out.push_str(&format!(
            "Earlier commits on this branch: {proven} of {} proven. Only the tip counts.\n",
            earlier.len()
        ));
    }
    out
}

/// The branch's own commits below the tip, newest first, one per tree:
/// a proof commit and the commit it proves are one entry.
fn earlier_on_branch(
    w: &World,
    cx: &Context,
    tip: &Target,
    stop: Option<&str>,
) -> Result<Vec<(CommitInfo, State)>, Stop> {
    let log = w
        .git
        .log_first_parent(&cx.repo, &tip.commit, stop, MAX_HISTORY_COMMITS)
        .map_err(internal)?;
    let groups = group_by_tree(w, cx, &log)?;
    let mut out = Vec::new();
    for (newest, oldest) in groups.into_iter().skip(1) {
        let state = evidence::gather(w, cx, &newest.id, Reach::Local)?.state();
        out.push((oldest, state));
    }
    Ok(out)
}

/// Runs of commits with the same attested tree, newest first, as
/// (newest, oldest): looking up the newest finds the runs of all of them,
/// and the oldest is the commit that made the change.
fn group_by_tree(
    w: &World,
    cx: &Context,
    log: &[CommitInfo],
) -> Result<Vec<(CommitInfo, CommitInfo)>, Stop> {
    let mut groups: Vec<(CommitInfo, CommitInfo)> = Vec::new();
    let mut last_tree = String::new();
    for c in log {
        let tree = w.git.tree_of(&cx.repo, &c.id).map_err(internal)?;
        match groups.last_mut() {
            Some(g) if tree == last_tree => g.1 = c.clone(),
            _ => groups.push((c.clone(), c.clone())),
        }
        last_tree = tree;
    }
    Ok(groups)
}

// ---------------------------------------------------------------- explain

pub fn run_explain(w: &World, args: &LookupArgs) -> Exit {
    match explain(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

fn explain(w: &World, args: &LookupArgs) -> Result<Exit, Stop> {
    let (cx, is_jj) = open(w)?;
    if let Some(id) = &args.claim {
        return claim_view::explain_claim(w, &cx, is_jj, &args.name, id, args.json, args.style);
    }
    let target = resolve(w, &cx, is_jj, &args.name)?;
    let f = evidence::gather(w, &cx, &target.commit, reach(args.offline))?;
    let earlier = earlier_versions(w, &cx, &target, &f)?;
    let reasons = reasons(w, &cx, &target, &f, &earlier);
    let state = f.state();
    if args.json {
        let mut v = lookup_json(&target, &f, &earlier);
        v["schema"] = json!(EXPLAIN_SCHEMA);
        v["reasons"] = Value::Array(reasons.iter().map(|r| r.json.clone()).collect());
        return Ok(json_exit(state.code(), &v));
    }
    let mut out = first_line(&code_target(w, &cx, &target, &f)?);
    out.push_str(&format!(
        "{} {}: {}\n",
        state.marker(),
        state.headline(),
        meaning(state)
    ));
    if reasons.is_empty() && state == State::Failed {
        out.push_str("- the latest run failed, but it names no failing step or claim; read it with `vibecheck show`\n");
    } else if reasons.is_empty() {
        out.push_str("Nothing failed.\n");
    }
    for r in &reasons {
        out.push_str(&r.text);
    }
    out.push_str("Not proven:\n");
    // A reason above already says vibecheck.toml changed.
    let said = |l: &str| {
        reasons
            .iter()
            .any(|r| l.contains("vibecheck.toml") && r.text.contains("vibecheck.toml"))
    };
    for l in not_proven_lines(f.latest())
        .into_iter()
        .filter(|l| !said(l))
    {
        out.push_str(&format!("  - {l}\n"));
    }
    Ok(Exit {
        code: state.code(),
        stdout: screen(args.style, &out),
    })
}

pub struct Reason {
    pub text: String,
    pub json: Value,
}

fn reason(kind: &str, text: String, mut json: Value) -> Reason {
    json["kind"] = json!(kind);
    json["says"] = json!(text.trim_end());
    Reason {
        text: format!("- {text}"),
        json,
    }
}

/// One reason per line why this code is not proven, plus the warnings that
/// hold even when it is.
fn reasons(
    w: &World,
    cx: &Context,
    t: &Target,
    f: &Findings,
    earlier: &[(String, State)],
) -> Vec<Reason> {
    let mut out = Vec::new();
    for p in &f.cant_tell {
        out.push(reason(
            "cant_tell",
            format!("evidence at {} fails its checks: {}\n", p.source, p.why),
            json!({"source": p.source, "why": p.why}),
        ));
    }
    match (f.state(), f.latest()) {
        (State::Failed, Some(run)) => {
            out.extend(failed_steps(w, cx, run));
            out.extend(claim_failures(&run.bundle));
        }
        (State::Recorded, _) => out.push(reason(
            "recorded_only",
            format!(
                "{} short run records mention this code, but no full results (bundle and logs) were found here, so nothing was checked. Run `vibecheck` to check it here.\n",
                f.records.len()
            ),
            json!({"records": f.records.len()}),
        )),
        (State::NotRun, _) => out.push(not_run_reason(t, f, earlier)),
        _ => {}
    }
    out.extend(warnings(f));
    out
}

fn not_run_reason(t: &Target, f: &Findings, earlier: &[(String, State)]) -> Reason {
    let mut text = "no run of this code was found, here or in any commit.".to_string();
    if !earlier.is_empty() {
        text.push_str(&format!(
            " {} earlier versions of this jj change were run, but a run of other code does not count.",
            earlier.len()
        ));
    }
    text.push_str(" Run `vibecheck` on it.\n");
    reason(
        "not_run",
        text,
        json!({"commit": t.commit, "tree_hash": f.tree}),
    )
}

/// The claim lines of a failed run that say why it failed, word for word
/// as the run printed them: a claim not shown or broken, a flag, or no new
/// claim and no reason.
fn claim_failures(b: &Attestation) -> Vec<Reason> {
    let text = crate::flow::show::claims_text(b, &[]);
    let mut entries: Vec<String> = Vec::new();
    for line in text.lines() {
        // A claim's own line is indented two spaces; its details, more.
        match entries.last_mut() {
            Some(e) if line.starts_with("    ") => {
                e.push('\n');
                e.push_str(line);
            }
            _ => entries.push(line.to_string()),
        }
    }
    entries
        .into_iter()
        .filter(|e| {
            let head = e.trim_start();
            head.starts_with("[X]")
                || head.starts_with("[!]")
                || head.starts_with("no new claim and no reason")
        })
        .map(|e| {
            reason(
                "claim_failed",
                format!("{}\n", e.trim_start()),
                json!({"line": e.trim_start()}),
            )
        })
        .collect()
}

fn failed_steps(w: &World, cx: &Context, run: &Run) -> Vec<Reason> {
    failing(&run.bundle)
        .into_iter()
        .map(|s| {
            let tail = evidence::read_log(w, cx, &run.loc, &s.log_path)
                .map(|b| tail_lines(&b, EXPLAIN_TAIL_LINES))
                .unwrap_or_else(|e| vec![format!("(log unreadable: {e})")]);
            let mut text = format!(
                "check {} failed ({}): `{}`\n  {} of {}:\n",
                s.id,
                step_status(s),
                s.command,
                if tail.is_empty() {
                    "it printed nothing; no lines".to_string()
                } else {
                    format!("last {} lines", tail.len())
                },
                s.log_path
            );
            for l in &tail {
                text.push_str(&format!("  | {l}\n"));
            }
            reason(
                "check_failed",
                text,
                json!({
                    "check": s.id, "status": step_status(s), "command": s.command,
                    "required": s.required, "log_path": s.log_path, "tail": tail,
                }),
            )
        })
        .collect()
}

fn warnings(f: &Findings) -> Vec<Reason> {
    let mut out = Vec::new();
    if let Some(d) = f.disagreement() {
        let (kind, extra) = match &d {
            evidence::Disagreement::Checks(ids) => ("flaky", json!({"differ": ids})),
            evidence::Disagreement::ClaimRule(_) => ("claim_rule_differs", json!({})),
        };
        out.push(reason(
            kind,
            format!(
                "runs on this exact code disagree. {}\n",
                disagreement_text(&d)
            ),
            extra,
        ));
    }
    if let Some(run) = f.latest() {
        out.extend(base_warnings(&run.bundle));
        if run.bundle.change.config_changed {
            out.push(reason(
                "config_changed",
                "this change edits vibecheck.toml; a person should check it did not weaken the checks\n".into(),
                json!({}),
            ));
        }
        if run.signer == Signer::Unvouched {
            out.push(reason(
                "unvouched_signer",
                format!(
                    "signed by key {}, which is not in your trusted keys, so who ran it is not proven\n",
                    short(&run.bundle.signature.key_id)
                ),
                json!({"key_id": run.bundle.signature.key_id}),
            ));
        }
    }
    for n in &f.notes {
        out.push(reason("note", format!("{n}\n"), json!({})));
    }
    out
}

/// The run compared the change with itself, or its old-code copy never
/// set up: either way nothing about the change was shown by it.
pub fn base_warnings(b: &Attestation) -> Vec<Reason> {
    let mut out = Vec::new();
    if b.subject.base_commit == b.subject.head_commit {
        out.push(reason(
            "base_is_the_change",
            format!(
                "the run's base was the change itself ({}), so no claim was run on old code and nothing about the change was compared; run with --base origin/main (or the branch it lands on)\n",
                short(&b.subject.base_commit)
            ),
            json!({"base_commit": b.subject.base_commit}),
        ));
    }
    let failed: Vec<&StepRecord> = b
        .claims
        .iter()
        .flat_map(|c| &c.base_setup)
        .filter(|s| !step_ok(s))
        .collect();
    for s in failed {
        out.push(reason(
            "base_setup_failed",
            format!(
                "setup on the old-code copy failed: {} ({}), log {}\n",
                s.id,
                step_status(s),
                log_name(s)
            ),
            json!({"step": s.id, "status": step_status(s), "log": log_name(s)}),
        ));
    }
    out
}

fn tail_lines(bytes: &[u8], n: usize) -> Vec<String> {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..]
        .iter()
        .map(|l| l.chars().take(400).collect())
        .collect()
}

// ---------------------------------------------------------------- logs

pub fn run_logs(w: &World, args: &LogsArgs) -> Exit {
    match logs(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

/// Only a log from a run that passed every check is printed: a log from
/// evidence that fails its checks could say anything.
fn logs(w: &World, args: &LogsArgs) -> Result<Exit, Stop> {
    let (cx, is_jj) = open(w)?;
    let target = resolve(w, &cx, is_jj, &args.name)?;
    let f = evidence::gather(w, &cx, &target.commit, Reach::Fetch)?;
    let Some(run) = f.latest() else {
        let none = format!(
            "{} is {}: no checked run of this code, so no log to show",
            short(&target.commit),
            f.state().headline()
        );
        return match unchecked_failed_log(w, &cx, &target, &f, args)? {
            Some(stdout) => {
                w.proc.stderr_line(&format!(
                    "vibecheck: {none}; printing the log of a FAILED run on this checkout instead"
                ));
                Ok(Exit {
                    code: EXIT_PASS,
                    stdout,
                })
            }
            None => Err(Stop::Usage(none)),
        };
    };
    let b = &run.bundle;
    // By log name first: a claim's old-code and new-code runs share its id.
    let steps = b.all_steps();
    let step = steps
        .iter()
        .find(|s| log_name(s) == args.check)
        .or_else(|| steps.iter().find(|s| s.id == args.check))
        .ok_or_else(|| {
            Stop::Usage(format!(
                "the latest run has no log {:?}; it has {}",
                args.check,
                log_names(b).join(", ")
            ))
        })?;
    let bytes = evidence::read_log(w, &cx, &run.loc, &step.log_path).map_err(internal)?;
    let stdout = match args.tail {
        Some(n) => {
            let mut s = tail_lines(&bytes, n).join("\n");
            s.push('\n');
            s
        }
        None => String::from_utf8_lossy(&bytes).into_owned(),
    };
    Ok(Exit {
        code: EXIT_PASS,
        stdout,
    })
}

/// A failed run's log from this checkout's `.vibecheck/out/`, when no run of
/// this code checks out: such as a run a formatter failed by editing tracked
/// files, which never counts as evidence. Only a bundle whose signature is
/// authentic, that attests this tree and failed, and only a log that matches
/// its hash. Every line says where it is from, and no verdict uses it.
fn unchecked_failed_log(
    w: &World,
    cx: &Context,
    t: &Target,
    f: &Findings,
    args: &LogsArgs,
) -> Result<Option<String>, Stop> {
    let commits = std::iter::once(&t.commit).chain(&f.same_code);
    for commit in commits {
        let dir = cx.repo.join(evidence::OUT_DIR).join(commit);
        let file = dir.join(crate::bundle::BUNDLE_FILE);
        if !w.fs.exists(&file).map_err(internal)? {
            continue;
        }
        let Ok(bytes) = w.fs.read(&file, crate::limits::MAX_BUNDLE_BYTES) else {
            continue;
        };
        let Ok(b) = crate::validate::check_authentic(&bytes, &cx.trust) else {
            continue;
        };
        if b.subject.tree_hash != f.tree || b.result != Verdict::Fail {
            continue;
        }
        let steps = b.all_steps();
        let Some(step) = steps
            .iter()
            .find(|s| log_name(s) == args.check)
            .or_else(|| steps.iter().find(|s| s.id == args.check))
        else {
            continue;
        };
        let loc = evidence::Loc::Disk(dir.clone());
        let Ok(bytes) = evidence::read_log(w, cx, &loc, &step.log_path) else {
            continue;
        };
        if crate::digest::sha256_hex(&bytes) != step.log_sha256 {
            continue;
        }
        let label = format!("[from a FAILED run of {}, not checked] ", short(commit));
        let lines: Vec<String> = match args.tail {
            Some(n) => tail_lines(&bytes, n),
            None => String::from_utf8_lossy(&bytes)
                .lines()
                .map(str::to_string)
                .collect(),
        };
        let mut out = String::new();
        for l in lines {
            out.push_str(&label);
            out.push_str(&l);
            out.push('\n');
        }
        return Ok(Some(out));
    }
    Ok(None)
}

/// A step's log path without `logs/` and `.log`, such as `tests`,
/// `setup/1` or `claims/before/<claim id>`: unique within a bundle.
pub fn log_name(s: &StepRecord) -> String {
    let p = s.log_path.strip_prefix("logs/").unwrap_or(&s.log_path);
    p.strip_suffix(".log").unwrap_or(p).to_string()
}

pub fn log_names(b: &Attestation) -> Vec<String> {
    b.all_steps().into_iter().map(log_name).collect()
}

// ---------------------------------------------------------------- history

pub fn run_history(w: &World, args: &HistoryArgs) -> Exit {
    match history(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

fn check_since(since: &str) -> Result<(), Stop> {
    let b = since.as_bytes();
    let digits = [0, 1, 2, 3, 5, 6, 8, 9]
        .iter()
        .all(|&i| b.get(i).is_some_and(u8::is_ascii_digit));
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' || !digits {
        return Err(Stop::Usage(format!("--since {since:?} is not YYYY-MM-DD")));
    }
    Ok(())
}

/// Every change that landed on a branch, newest first, with its state. A
/// gap (landed with no evidence) is the point of an audit, so it is marked.
fn history(w: &World, args: &HistoryArgs) -> Result<Exit, Stop> {
    if let Some(s) = &args.since {
        check_since(s)?;
    }
    let (cx, is_jj) = open(w)?;
    let target = resolve(w, &cx, is_jj, &args.branch)?;
    let fetch_note = if args.offline {
        None
    } else {
        evidence::fetch_all(w, &cx)
    };
    let log = w
        .git
        .log_first_parent(&cx.repo, &target.commit, None, args.limit)
        .map_err(internal)?;
    let since_day = args.since.clone().unwrap_or_default();
    let log: Vec<CommitInfo> = log
        .into_iter()
        .take_while(|c| when(c.committed_unix)[..10] >= *since_day)
        .collect();
    let mut rows = Vec::new();
    for (newest, oldest) in group_by_tree(w, &cx, &log)? {
        // A commit from before vibecheck was set up was never meant to have a run.
        let set_up = w
            .git
            .read_file_at(
                &cx.repo,
                &newest.id,
                crate::config::CONFIG_FILE,
                crate::limits::MAX_CONFIG_BYTES,
            )
            .map_err(internal)?
            .is_some();
        if !set_up {
            continue;
        }
        let f = evidence::gather(w, &cx, &newest.id, Reach::Local)?;
        rows.push((oldest, f.state()));
    }
    let all_proven = rows.iter().all(|(_, s)| *s == State::Proven);
    let code = if all_proven { EXIT_PASS } else { 1 };
    let stdout = if args.json {
        format!("{}\n", history_json(args, &rows, fetch_note.as_ref()))
    } else {
        screen(args.style, &history_text(args, &rows, fetch_note.as_ref()))
    };
    Ok(Exit { code, stdout })
}

fn history_json(args: &HistoryArgs, rows: &[(CommitInfo, State)], note: Option<&String>) -> Value {
    json!({
        "schema": HISTORY_SCHEMA,
        "branch": args.branch,
        "since": args.since,
        "limit": args.limit,
        "changes": rows.iter().map(|(c, s)| json!({
            "commit": c.id,
            "subject": c.subject,
            "author": {"name": c.author, "self_reported": true},
            "committed_at": rfc3339_utc(c.committed_unix.saturating_mul(1000)),
            "state": s.as_str(),
            "gap": matches!(s, State::NotRun | State::Recorded),
        })).collect::<Vec<_>>(),
        "counts": counts_json(rows),
        "notes": note.into_iter().collect::<Vec<_>>(),
    })
}

fn counts_json(rows: &[(CommitInfo, State)]) -> Value {
    let n = |st: State| rows.iter().filter(|(_, s)| *s == st).count();
    json!({
        "landed": rows.len(),
        "proven_here": n(State::Proven),
        "failed": n(State::Failed),
        "recorded_not_checked": n(State::Recorded),
        "not_run": n(State::NotRun),
        "cant_tell": n(State::CantTell),
    })
}

fn history_text(args: &HistoryArgs, rows: &[(CommitInfo, State)], note: Option<&String>) -> String {
    let mut out = format!(
        "landed on {}{}\n",
        args.branch,
        args.since
            .as_ref()
            .map_or(String::new(), |s| format!(" since {s}"))
    );
    for (c, s) in rows {
        let subject: String = c.subject.chars().take(40).collect();
        out.push_str(&format!(
            "  {} {} {} {:<21} {subject}\n",
            s.marker(),
            &c.id[..c.id.len().min(8)],
            &when(c.committed_unix)[..10],
            s.headline()
        ));
    }
    let n = |st: State| rows.iter().filter(|(_, s)| *s == st).count();
    out.push_str(&format!(
        "{} landed · {} passed · {} failed · {} can't tell · {} landed with no record\n",
        rows.len(),
        n(State::Proven),
        n(State::Failed),
        n(State::CantTell),
        n(State::NotRun) + n(State::Recorded)
    ));
    if rows.len() == args.limit {
        out.push_str(&format!("(stopped at --limit {})\n", args.limit));
    }
    if let Some(n) = note {
        out.push_str(&format!("note: {n}\n"));
    }
    out
}

// ---------------------------------------------------------------- check

pub fn run_check(w: &World, args: &CheckArgs) -> Exit {
    match check(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

/// Plain `vibecheck`: if this exact code is already proven, says so without
/// running again; otherwise runs `verify` on it.
fn check(w: &World, args: &CheckArgs) -> Result<Exit, Stop> {
    let (cx, is_jj) = open(w)?;
    let mut verify_args = args.verify.clone();
    let name = if is_jj {
        let at = working_copy(w, &cx.repo)?;
        verify_args.head = at.clone();
        verify_args.jj = true;
        at
    } else {
        verify_args.head.clone()
    };
    let target = resolve(w, &cx, is_jj, &name)?;
    let dirty = !is_jj && !w.git.status(&cx.repo, true).map_err(internal)?.is_empty();
    if !args.rerun && !dirty {
        let f = evidence::gather(w, &cx, &target.commit, Reach::Fetch)?;
        if f.state() == State::Proven {
            let shown = if args.json {
                target.clone()
            } else {
                code_target(w, &cx, &target, &f)?
            };
            return Ok(report(
                &shown,
                &f,
                args.json,
                args.verify.style,
                "Already passed, so not run again. vibecheck --rerun runs it again.",
            ));
        }
    }
    // Uncommitted changes are refused first, by verify, whatever the base.
    if dirty && !verify_args.allow_dirty {
        return Ok(verify::run(w, &verify_args));
    }
    // Before the base: a repo with nothing set up should hear how to start.
    if w.git
        .read_file_at(
            &cx.repo,
            &target.commit,
            crate::config::CONFIG_FILE,
            crate::limits::MAX_CONFIG_BYTES,
        )
        .map_err(internal)?
        .is_none()
    {
        return Err(Stop::Usage(verify::not_set_up(&target.commit)));
    }
    if !args.base_given {
        verify_args.base = default_base(w, &cx, &verify_args.base, &target.commit)?;
    }
    let exit = verify::run(w, &verify_args);
    // No bundle was written (usage, dirty, internal, interrupted).
    if exit.code > 1 {
        return Ok(exit);
    }
    if args.json {
        // verify may have just made this machine's key; trust it as own.
        let cx = evidence::context(w, &cx.repo, load_trust(w, &[])?);
        let f = evidence::gather(w, &cx, &target.commit, Reach::Local)?;
        return Ok(report(&target, &f, true, args.verify.style, ""));
    }
    Ok(exit)
}

/// The commit a person made, when the one asked about only adds vibecheck's
/// own records on top of it (same tree but .vibecheck/).
fn code_target(w: &World, cx: &Context, t: &Target, f: &Findings) -> Result<Target, Stop> {
    let Some(code) = f.same_code.last() else {
        return Ok(t.clone());
    };
    let info = w.git.commit_info(&cx.repo, code).map_err(internal)?;
    Ok(Target {
        commit: code.clone(),
        info,
        ..t.clone()
    })
}

fn report(t: &Target, f: &Findings, json: bool, style: Style, note: &str) -> Exit {
    if json {
        let mut v = lookup_json(t, f, &[]);
        if !note.is_empty() {
            v["note"] = json!(note);
        }
        return json_exit(f.state().code(), &v);
    }
    Exit {
        code: f.state().code(),
        stdout: screen(style, &format!("{}{note}\n", lookup_text(t, f, &[]))),
    }
}

/// Where to look for the branch a change lands on, in order, when no
/// `--base` is given.
const BASE_CANDIDATES: [&str; 5] = [
    "main",
    "origin/main",
    "origin/HEAD",
    "master",
    "origin/master",
];

/// The base plain `vibecheck` compares against: the first of
/// `BASE_CANDIDATES` that names a commit other than the change itself. In a
/// repo that commits straight to main, `main` is the change, so the branch
/// it lands on upstream is used. Never the change itself: then every claim
/// would look kept and nothing about the change would be compared.
fn default_base(w: &World, cx: &Context, base: &str, head: &str) -> Result<String, Stop> {
    let mut candidates: Vec<String> = vec![base.to_string()];
    candidates.extend(BASE_CANDIDATES.iter().map(|c| (*c).to_string()));
    candidates.dedup();
    let mut is_change = Vec::new();
    for c in &candidates {
        let rev = match c.strip_prefix("origin/") {
            Some(_) => format!("refs/remotes/{c}"),
            None => c.clone(),
        };
        let Some(tip) = w.git.resolve_commit(&cx.repo, &rev).map_err(internal)? else {
            continue;
        };
        // A base the change sits on or equals has none of the change left
        // to compare.
        let mb = w.git.merge_base(&cx.repo, &tip, head).map_err(internal)?;
        if tip == head || mb.as_deref() == Some(head) {
            is_change.push(c.clone());
            continue;
        }
        if let Some(newer) = newer_upstream(w, cx, c, &tip, head)? {
            w.proc.stderr_line(&format!(
                "vibecheck: comparing against {newer}: local {c} is behind it (pass --base to \
                 choose another)"
            ));
            return Ok(newer);
        }
        w.proc.stderr_line(&format!(
            "vibecheck: comparing against {c} (pass --base to choose another)"
        ));
        return Ok(c.clone());
    }
    Err(Stop::Usage(if is_change.is_empty() {
        "no main or master branch here to compare this change with. Pass --base <the commit this change starts from>, such as --base HEAD~1".to_string()
    } else {
        "nothing to compare this change with yet. Pass --base <the commit before it>, such as --base HEAD~1".to_string()
    }))
}

/// `origin/<c>` when local `c` is an older copy of it: an ancestor of it,
/// and it is not the change itself. A stale local branch would count every
/// commit upstream gained since as part of the change.
fn newer_upstream(
    w: &World,
    cx: &Context,
    c: &str,
    tip: &str,
    head: &str,
) -> Result<Option<String>, Stop> {
    if c.starts_with("origin/") {
        return Ok(None);
    }
    let rev = format!("refs/remotes/origin/{c}");
    let Some(up) = w.git.resolve_commit(&cx.repo, &rev).map_err(internal)? else {
        return Ok(None);
    };
    let mb = |a: &str, b: &str| w.git.merge_base(&cx.repo, a, b).map_err(internal);
    let behind = up != tip && mb(tip, &up)?.as_deref() == Some(tip);
    let is_change = up == head || mb(&up, head)?.as_deref() == Some(head);
    Ok((behind && !is_change).then(|| format!("origin/{c}")))
}

/// jj's working-copy commit, or its parent when it is empty (a fresh `jj
/// new`). A commit jj holds with unresolved conflicts is refused.
fn working_copy(w: &World, repo: &Path) -> Result<String, Stop> {
    let at =
        w.jj.resolve(repo, "@")
            .map_err(Stop::Usage)?
            .ok_or_else(|| Stop::Usage("jj has no working-copy commit here".into()))?;
    let chosen = if at.empty {
        w.jj.resolve(repo, "@-")
            .map_err(Stop::Usage)?
            .ok_or_else(|| {
                Stop::Usage("the working copy is empty and has no single parent".into())
            })?
    } else {
        at
    };
    if chosen.conflict {
        return Err(Stop::Usage(format!(
            "jj holds {} with unresolved conflicts; resolve them first",
            short(&chosen.commit)
        )));
    }
    Ok(chosen.commit)
}
