//! One seed, one scenario: build a repo and a config from the seed, maybe run
//! `verify` once cleanly (so a re-run must replace a real bundle), then run it
//! again with faults, and check invariants 1 to 7 against what really happened.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::bundle::{file_bytes, Attestation, StepRecord, Verdict, BUNDLE_FILE};
use crate::claims::CLAIMS_FILE;
use crate::config::{self, Config, CONFIG_FILE};
use crate::digest::sha256_hex;
use crate::flow::evidence::{self, Reach, State as Lookup};
use crate::flow::validate::{self, ValidateArgs};
use crate::flow::verify::{self, VerifyArgs};
use crate::keys::{
    encode_public_key, encode_signing_key, signing_key_from_seed, Trust, PUBLIC_KEY_FILE,
    SIGNING_KEY_FILE,
};
use crate::sim::rng::Rng;
use crate::sim::world::{Commit, Fault, Node, Sim, State, Truth};
use crate::traits::{RunOutcome, World};
use crate::validate::{check_authentic, check_bundle};

const REPO: &str = "/repo";
const HOME: &str = "/home/u";

/// What a seed did, for coverage and determinism checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// `None` when the simulated process crashed, so it has no exit code.
    pub exit: Option<i32>,
    pub faults: Vec<Fault>,
    /// What the published bundle says about the change, for coverage:
    /// "shown", "not shown", "not set up", "claims fail" or "none".
    pub outcome: &'static str,
    /// A digest of everything observable, to check runs reproduce.
    pub trace: String,
}

struct Ctx {
    head: String,
    config: Config,
    args: VerifyArgs,
    out_dir: PathBuf,
    /// Open trust, the most permissive validator: the invariants must
    /// hold for anything any machine would accept.
    trust: Trust,
    prior: Option<Vec<u8>>,
    checkout: BTreeMap<PathBuf, Node>,
    exit: Option<i32>,
    /// The change edited kept claim k1's test, so its old test must run too.
    old_test: bool,
}

pub fn run_seed(seed: u64) -> Result<Report, String> {
    run_seed_with(seed, false)
}

/// `lie` makes the runner report success whatever the check did, to show
/// the checker catches a false pass.
pub fn run_seed_with(seed: u64, lie: bool) -> Result<Report, String> {
    let mut rng = Rng::new(seed);
    let (state, mut ctx) = build(&mut rng, seed);
    let sim = Sim {
        state: RefCell::new(state),
    };
    let w = World {
        clock: &sim,
        fs: &sim,
        git: &sim,
        proc: &sim,
        jj: &sim,
    };
    ctx.prior = prior_run(&sim, &w, &ctx)?;
    ctx.checkout = checkout(&sim.state.borrow());
    arm_faults(&mut sim.state.borrow_mut(), lie);
    let exit = verify::run(&w, &ctx.args).code;
    let crashed = {
        let mut s = sim.state.borrow_mut();
        s.faults_on = false;
        let crashed = s.crashed;
        s.crashed = false;
        crashed
    };
    ctx.exit = (!crashed).then_some(exit);
    if let Err(e) = check_invariants(&sim, &w, &ctx) {
        let s = sim.state.borrow();
        return Err(format!(
            "seed {seed}: {e}\n  exit: {:?}\n  faults: {:?}\n  stderr:\n    {}",
            ctx.exit,
            s.hits,
            s.stderr.join("\n    ")
        ));
    }
    let s = sim.state.borrow();
    let trace = sha256_hex(format!("{:?}{:?}{:?}", s.stderr, s.fs, s.hits).as_bytes());
    let outcome = match s.fs.get(&ctx.out_dir.join(BUNDLE_FILE)) {
        Some(Node::File(b)) => match check_authentic(b, &ctx.trust).ok().and_then(|b| b.claims) {
            Some(c) => match c.evidence {
                Some(crate::bundle::EvidenceKind::Shown) => "shown",
                Some(crate::bundle::EvidenceKind::NotShown) => "not shown",
                Some(crate::bundle::EvidenceKind::NotSetUp) => "not set up",
                None if !c.new.is_empty() || !c.kept.is_empty() => "claims fail",
                None => "none",
            },
            None => "none",
        },
        _ => "none",
    };
    Ok(Report {
        exit: ctx.exit,
        outcome,
        faults: s.hits.iter().map(|(f, _)| *f).collect(),
        trace,
    })
}

fn oid(seed: u64, what: &str) -> String {
    sha256_hex(format!("{seed}-{what}").as_bytes())[..40].to_string()
}

fn gen_config(rng: &mut Rng) -> String {
    let mut t = String::from("version = 0\n[env]\npass = [\"PATH\", \"HOME\"]\n");
    if rng.chance(500) {
        t.push_str("cache_dirs = [\"target\"]\n");
    }
    for _ in 0..rng.below(3) {
        let secs = rng.range(1, 600);
        t.push_str(&format!(
            "[[setup]]\nrun = \"fetch\"\ntimeout_secs = {secs}\n"
        ));
    }
    let n = rng.range(1, 4);
    let must = rng.below(n);
    for i in 0..n {
        let required = i == must || rng.chance(500);
        let secs = rng.range(1, 600);
        t.push_str(&format!(
            "[[check]]\nid = \"c{i}\"\nkind = \"test\"\nrun = \"check {i}\"\n\
             required = {required}\ntimeout_secs = {secs}\n"
        ));
    }
    t
}

fn commits(rng: &mut Rng, seed: u64, head_config: &str) -> (Commit, Commit) {
    let base_config = if rng.chance(300) {
        gen_config(rng)
    } else {
        head_config.to_string()
    };
    let mut files = BTreeMap::new();
    files.insert("README".to_string(), b"hello\n".to_vec());
    files.insert("src/lib.rs".to_string(), b"fn a() {}\n".to_vec());
    files.insert(CONFIG_FILE.to_string(), base_config.into_bytes());
    let base = Commit {
        tree: oid(seed, "base-tree"),
        files: files.clone(),
    };
    files.insert("src/lib.rs".to_string(), b"fn a() {}\nfn b() {}\n".to_vec());
    if rng.chance(500) {
        files.insert("src/new.rs".to_string(), b"fn c() {}\n".to_vec());
    }
    files.insert(CONFIG_FILE.to_string(), head_config.as_bytes().to_vec());
    let head = Commit {
        tree: oid(seed, "head-tree"),
        files,
    };
    (base, head)
}

const KEPT_CLAIM: &str = "[[claim]]\nid = \"k1\"\nsays = \"Kept claim.\"\n\
    [claim.test]\nrun = \"claim k1\"\nfiles = [\"tests/k1.test\"]\nfails_with = \"AssertionError\"\n";
const NEW_CLAIM: &str = "[[claim]]\nid = \"n1\"\nsays = \"New claim.\"\n\
    [claim.test]\nrun = \"claim n1\"\nfiles = [\"tests/n1.test\"]\nfails_with = \"AssertionError\"\n";
const TRUE_CLAIM: &str = "[[claim]]\nid = \"t1\"\nsays = \"Already true.\"\n\
    [claim.test]\nrun = \"claim t1\"\nfiles = [\"tests/t1.test\"]\nalready_true = true\n";

/// Claims, from the seed rather than a new draw: none, a new one, kept
/// and new, one removed, or one added as already true. True when kept
/// claim k1's test is edited.
fn add_claims(seed: u64, base: &mut Commit, head: &mut Commit) -> bool {
    let (at_base, at_head): (&[&str], &[&str]) = match seed % 5 {
        0 => return false,
        1 => (&[], &[NEW_CLAIM]),
        2 => (&[KEPT_CLAIM], &[KEPT_CLAIM, NEW_CLAIM]),
        3 => (&[KEPT_CLAIM], &[]),
        _ => (&[], &[TRUE_CLAIM]),
    };
    for (commit, claims) in [(&mut *base, at_base), (&mut *head, at_head)] {
        if claims.is_empty() && seed % 5 != 3 {
            continue;
        }
        let text = format!("version = 0\n{}", claims.concat());
        commit
            .files
            .insert(CLAIMS_FILE.to_string(), text.into_bytes());
        for f in ["tests/k1.test", "tests/n1.test", "tests/t1.test"] {
            commit.files.insert(f.to_string(), b"test\n".to_vec());
        }
    }
    // Some kept claims get their test edited, so its old version runs too.
    // Chosen so no kept failing seed changes scenario.
    let edited = seed % 5 == 2 && (seed / 5) % 4 == 2;
    if edited {
        head.files
            .insert("tests/k1.test".to_string(), b"weaker test\n".to_vec());
    }
    edited
}

/// Checks run together for most seeds, some sharing a lock. From the
/// seed, not a new draw, so existing seeds keep their scenarios.
fn together(mut config_text: String, seed: u64) -> String {
    if !seed.is_multiple_of(4) {
        let together = format!("version = 0\nparallel = {}\n", 2 + seed % 3);
        config_text = config_text.replacen("version = 0\n", &together, 1);
        if seed.is_multiple_of(5) {
            for i in 0..2 {
                let run = format!("run = \"check {i}\"\n");
                config_text = config_text.replacen(&run, &format!("{run}locks = [\"db\"]\n"), 1);
            }
        }
    }
    config_text
}

fn build(rng: &mut Rng, seed: u64) -> (State, Ctx) {
    let mut config_text = gen_config(rng);
    // From the seed, not a new draw, so existing seeds keep their scenarios.
    if seed.is_multiple_of(3) {
        config_text.push_str(&format!(
            "[runs]\nremote = \"origin\"\nbranch = \"vibecheck-runs\"\nfull_results = {}\n",
            seed.is_multiple_of(2)
        ));
    }
    config_text = together(config_text, seed);
    let (mut base, mut head) = commits(rng, seed, &config_text);
    let old_test = add_claims(seed, &mut base, &mut head);
    let (base_id, head_id) = (oid(seed, "base"), oid(seed, "head"));
    let mut s = empty_state(rng.fork());
    for dir in ["/tmp", "/repo/.git", "/home/u/.config/vibecheck"] {
        s.mkdirs(Path::new(dir)).unwrap();
    }
    let key = signing_key_from_seed(rng.bytes(32).try_into().unwrap());
    let conf = Path::new(HOME).join(".config/vibecheck");
    // A fresh machine with no key, so verify must create one. Chosen
    // from the seed rather than a new draw, so existing seeds keep their
    // scenarios.
    if !seed.is_multiple_of(8) {
        s.put_file(
            &conf.join(SIGNING_KEY_FILE),
            encode_signing_key(&key).into_bytes(),
        )
        .unwrap();
        let public = encode_public_key(&key.verifying_key());
        s.put_file(&conf.join(PUBLIC_KEY_FILE), public.into_bytes())
            .unwrap();
    }
    s.put_file(Path::new("/repo/.git/index"), b"index".to_vec())
        .unwrap();
    for (rel, bytes) in &head.files {
        let path = Path::new(REPO).join(rel);
        s.mkdirs(path.parent().unwrap()).unwrap();
        s.put_file(&path, bytes.clone()).unwrap();
    }
    let dirty = rng.chance(80);
    if dirty {
        s.put_file(Path::new("/repo/notes.txt"), b"wip".to_vec())
            .unwrap();
    }
    s.history = vec![base_id.clone(), head_id.clone()];
    s.refs.insert("main".into(), base_id.clone());
    s.refs.insert("HEAD".into(), head_id.clone());
    s.commits.insert(base_id, base);
    s.commits.insert(head_id.clone(), head);
    if rng.chance(700) {
        s.remote = Some("https://user:secret@example.com/r.git".into());
    }
    let mut args = verify_args(rng, dirty);
    if seed % 7 < 3 {
        args.nothing_to_show = Some("refactor, same behavior".into());
    }
    let out_dir = match &args.out {
        Some(p) => p.clone(),
        None => Path::new(REPO).join(".vibecheck/out").join(&head_id),
    };
    let ctx = Ctx {
        head: head_id,
        config: config::parse(config_text.as_bytes()).unwrap(),
        args,
        out_dir,
        trust: Trust::default(),
        prior: None,
        checkout: BTreeMap::new(),
        exit: None,
        old_test,
    };
    (s, ctx)
}

fn empty_state(rng: Rng) -> State {
    let mut env = BTreeMap::new();
    env.insert("PATH".to_string(), "/usr/bin".to_string());
    env.insert("HOME".to_string(), HOME.to_string());
    State {
        rng,
        fs: BTreeMap::new(),
        repo: PathBuf::from(REPO),
        commits: BTreeMap::new(),
        history: Vec::new(),
        refs: BTreeMap::new(),
        worktrees: BTreeMap::new(),
        remote: None,
        env,
        ops: 0,
        mono: 1_000,
        wall_ms: 1_795_789_302_000,
        wall_jump: 0,
        faults_on: false,
        per_mille: 0,
        crash_at: None,
        interrupt_at: None,
        jump_at: None,
        disk_full: 0,
        crashed: false,
        interrupted: false,
        stderr: Vec::new(),
        truths: Vec::new(),
        run: 0,
        worktrees_tried: Vec::new(),
        hits: Vec::new(),
        lie: false,
        jobs: Vec::new(),
        next_job: 0,
    }
}

fn verify_args(rng: &mut Rng, dirty: bool) -> VerifyArgs {
    let out = match rng.below(20) {
        0 | 1 => Some(PathBuf::from("/tmp/out/bundle")),
        2 => Some(PathBuf::from("/repo/out")),
        3 => Some(PathBuf::from("/repo/.vibecheck/custom")),
        _ => None,
    };
    VerifyArgs {
        base: "main".into(),
        head: "HEAD".into(),
        out,
        session: None,
        keep_worktree: rng.chance(100),
        allow_dirty: dirty && rng.chance(300),
        nothing_to_show: None,
        style: crate::screen::Style::Plain,
        platform: "sim".into(),
        version: "0.0.0".into(),
        jj: false,
    }
}

/// A clean run first, half the time, so the faulty run has a bundle to replace.
fn prior_run(sim: &Sim, w: &World, ctx: &Ctx) -> Result<Option<Vec<u8>>, String> {
    if !sim.state.borrow_mut().rng.chance(500) {
        return Ok(None);
    }
    let args = VerifyArgs {
        keep_worktree: false,
        ..ctx.args.clone()
    };
    let code = verify::run(w, &args).code;
    let mut s = sim.state.borrow_mut();
    // Undo the prior run's proof commit, so the faulty run verifies the same
    // head and has that bundle to replace.
    s.refs.insert("HEAD".into(), ctx.head.clone());
    s.run = 1;
    s.stderr.clear();
    s.worktrees_tried.clear();
    if code > 1 {
        return Ok(None);
    }
    match s.fs.get(&ctx.out_dir.join(BUNDLE_FILE)) {
        Some(Node::File(b)) => Ok(Some(b.clone())),
        _ => Err(format!("clean prior run exited {code} without a bundle")),
    }
}

fn arm_faults(s: &mut State, lie: bool) {
    s.run = 1;
    s.lie = lie;
    s.faults_on = true;
    s.per_mille = [0, 5, 20, 60][s.rng.below(4) as usize];
    // Each is armed only some of the time, so most runs get far.
    let ops = s.ops;
    let at = |rng: &mut Rng, per_mille| rng.chance(per_mille).then(|| ops + 1 + rng.below(160));
    s.crash_at = at(&mut s.rng, 300);
    s.interrupt_at = at(&mut s.rng, 250);
    s.jump_at = at(&mut s.rng, 200);
}

/// The user's checkout and index: everything under the repo except
/// `.vibecheck/` (ignored, and where proofs are committed) and git's own
/// worktree bookkeeping.
fn checkout(s: &State) -> BTreeMap<PathBuf, Node> {
    let skip = [
        Path::new(REPO).join(".vibecheck"),
        Path::new(REPO).join(".git/worktrees"),
    ];
    s.fs.iter()
        .filter(|(k, _)| k.starts_with(REPO) && !skip.iter().any(|p| k.starts_with(p)))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn check_invariants(sim: &Sim, w: &World, ctx: &Ctx) -> Result<(), String> {
    let s = sim.state.borrow();
    let bundles = signed_bundles(&s, ctx)?;
    check_published(ctx, &bundles)?;
    check_worktrees(&s, ctx)?;
    if checkout(&s) != ctx.checkout {
        return Err("invariant 6: the user's checkout or index changed".into());
    }
    check_together(&s, &ctx.config)?;
    drop(s);
    check_validate_agrees(w, ctx, &bundles)?;
    check_lookup(w, ctx, &bundles)
}

/// Invariant 7: a lookup of the head says proven only on the strength of a
/// bundle that really passed: one on disk that invariant 1 checked against
/// what ran, or the faultless prior run's.
fn check_lookup(w: &World, ctx: &Ctx, bundles: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    let cx = evidence::context(w, Path::new(REPO), ctx.trust.clone());
    let f = evidence::gather(w, &cx, &ctx.head, Reach::Fetch)
        .map_err(|e| format!("invariant 7: lookup stopped: {}", e.message()))?;
    if f.state() != Lookup::Proven {
        return Ok(());
    }
    let latest = f.latest().ok_or("invariant 7: proven with no run")?;
    let bytes = file_bytes(&latest.bundle)?;
    let backed = latest.bundle.result == Verdict::Pass
        && (bundles.iter().any(|(_, b)| *b == bytes) || ctx.prior.as_ref() == Some(&bytes));
    if !backed {
        return Err(format!(
            "invariant 7: lookup says proven from {} with no bundle that really passed",
            latest.source
        ));
    }
    Ok(())
}

/// Checks really ran no more than `parallel` at a time, and two that
/// share a lock never ran at the same time, in any run of this seed.
fn check_together(s: &State, config: &Config) -> Result<(), String> {
    let mut spans = Vec::new();
    for t in &s.truths {
        let step = config
            .checks
            .iter()
            .find(|c| t.log_path.ends_with(&c.log_path));
        if let Some(step) = step {
            spans.push((t.run, t.started, t.ended, step));
        }
    }
    for (i, a) in spans.iter().enumerate() {
        let overlapping: Vec<_> = spans
            .iter()
            .enumerate()
            .filter(|(j, b)| *j != i && a.0 == b.0 && b.1 <= a.1 && a.1 < b.2)
            .map(|(_, b)| b.3)
            .collect();
        if overlapping.len() + 1 > config.parallel {
            return Err(format!(
                "{} checks ran at once, more than parallel = {}",
                overlapping.len() + 1,
                config.parallel
            ));
        }
        if let Some(b) = overlapping
            .iter()
            .find(|b| b.locks.iter().any(|l| a.3.locks.contains(l)))
        {
            return Err(format!(
                "{} and {} share a lock but ran together",
                a.3.id, b.id
            ));
        }
    }
    Ok(())
}

/// Every signed `attestation.json` on the machine. Invariant 2: each one's
/// logs match its hashes. Invariant 1: each one records what really ran, and
/// says pass only if every required check really exited 0 in time.
fn signed_bundles(s: &State, ctx: &Ctx) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    let mut found = Vec::new();
    for (path, node) in &s.fs {
        let Node::File(bytes) = node else { continue };
        if path.file_name().and_then(|n| n.to_str()) != Some(BUNDLE_FILE) {
            continue;
        }
        let Ok(bundle) = check_authentic(bytes, &ctx.trust) else {
            continue;
        };
        let dir = path.parent().ok_or("bundle at root")?;
        for step in bundle.setup.iter().chain(&bundle.checks) {
            let on_disk = match s.fs.get(&dir.join(&step.log_path)) {
                Some(Node::File(b)) => sha256_hex(b),
                _ => String::new(),
            };
            if on_disk != step.log_sha256 {
                return Err(format!(
                    "invariant 2: {} has a log that does not match",
                    path.display()
                ));
            }
        }
        let run = usize::from(ctx.prior.as_ref() != Some(bytes));
        check_truth(s, &bundle, run, ctx)
            .map_err(|e| format!("invariant 1: {}: {e}", path.display()))?;
        found.push((path.clone(), bytes.clone()));
    }
    Ok(found)
}

fn recorded(r: &StepRecord) -> RunOutcome {
    RunOutcome {
        exit_code: r.exit_code,
        signal: r.signal,
        timed_out: r.timed_out,
        log_limit_exceeded: r.log_limit_exceeded,
    }
}

fn truly_ok(t: &Truth) -> bool {
    t.outcome.exit_code == Some(0) && !t.outcome.timed_out && !t.outcome.log_limit_exceeded
}

fn check_truth(s: &State, b: &Attestation, run: usize, ctx: &Ctx) -> Result<(), String> {
    let config = &ctx.config;
    let truths: Vec<&Truth> = s.truths.iter().filter(|t| t.run == run).collect();
    let find = |log_path: &str| truths.iter().find(|t| t.log_path.ends_with(log_path));
    let records: Vec<&StepRecord> = b.setup.iter().chain(&b.checks).collect();
    if records.len() != config.steps().count() {
        return Err("records a different number of steps than the config has".into());
    }
    for (rec, step) in records.iter().zip(config.steps()) {
        if rec.id != step.id || rec.required != step.required || rec.command != step.run {
            return Err(format!("step {} does not match the config", rec.id));
        }
        let t = find(&rec.log_path).ok_or(format!("records {}, which never ran", rec.id))?;
        if t.outcome != recorded(rec) || sha256_hex(&t.log) != rec.log_sha256 {
            return Err(format!("{} differs from what happened", rec.id));
        }
    }
    let in_base = |t: &Truth| {
        let p = t.log_path.to_string_lossy();
        p.contains("/logs/base/") || p.contains("/claims/before/")
    };
    let edited = truths.iter().any(|t| t.edited_tree && !in_base(t));
    let base_edited = truths.iter().any(|t| t.edited_tree && in_base(t));
    let passed = !edited
        && config
            .steps()
            .filter(|st| st.required)
            .all(|st| find(&st.log_path).is_some_and(|t| truly_ok(t)));
    if b.result == Verdict::Pass && !passed {
        return Err("FALSE PASS: says pass, but a required check did not succeed".into());
    }
    let Some(p) = &b.claims else {
        if b.result == Verdict::Fail && passed {
            return Err("says fail, but every required check succeeded".into());
        }
        return Ok(());
    };
    check_claims_truth(b, p, passed, base_edited, ctx.old_test, &truths)
}

/// The run's outcome, computed from what really happened in the simulated
/// processes, never from the bundle's own records, must be what it says.
fn check_claims_truth(
    b: &Attestation,
    p: &crate::bundle::ClaimsRecord,
    checks_passed: bool,
    base_edited: bool,
    old_test: bool,
    truths: &[&Truth],
) -> Result<(), String> {
    let find = |log_path: &str| {
        truths
            .iter()
            .find(|t| t.log_path.ends_with(log_path))
            .copied()
    };
    for rec in p.steps() {
        let t = find(&rec.log_path).ok_or(format!("records {}, which never ran", rec.log_path))?;
        if t.outcome != recorded(rec) || sha256_hex(&t.log) != rec.log_sha256 {
            return Err(format!("{} differs from what happened", rec.log_path));
        }
    }
    let ok = |path: &str| find(path).is_some_and(truly_ok);
    let base_ok = !base_edited && p.base_setup.iter().all(|s| ok(&s.log_path));
    let new: Vec<_> = p
        .new
        .iter()
        .map(|n| {
            let before = find(&n.before.log_path);
            let failed = before.is_some_and(|t| {
                matches!(t.outcome.exit_code, Some(c) if c != 0)
                    && t.outcome.signal.is_none()
                    && !t.outcome.timed_out
                    && !t.outcome.log_limit_exceeded
                    && t.log
                        .windows(n.fails_with.len())
                        .any(|w| w == n.fails_with.as_bytes())
            });
            vibecheck_result::NewClaim {
                failed_before: base_ok && failed,
                passed_after: ok(&n.after.log_path),
            }
        })
        .collect();
    // From the scenario, not the bundle: a kept claim whose test the change
    // edited holds only if its old test really ran on the new code and passed.
    let kept: Vec<bool> = p
        .kept
        .iter()
        .map(|k| {
            ok(&k.after.log_path)
                && (!(old_test && k.id == "k1") || ok(&crate::claims::old_test_log_path(&k.id)))
        })
        .collect();
    let truth =
        vibecheck_result::compute_outcome(checks_passed, p.set_up, &new, &kept, p.reason.is_some());
    match (b.result, truth) {
        (Verdict::Pass, None) => Err(format!(
            "FALSE PASS: says pass ({:?}), but what ran gives fail",
            p.evidence
        )),
        (Verdict::Pass, Some(e)) if p.evidence.map(|x| x.headline()) != Some(headline(e)) => {
            Err(format!("says {:?}, but what ran gives {e:?}", p.evidence))
        }
        (Verdict::Fail, Some(e)) => Err(format!("says fail, but what ran gives {e:?}")),
        _ => Ok(()),
    }
}

fn headline(e: vibecheck_result::Evidence) -> &'static str {
    use crate::bundle::EvidenceKind;
    match e {
        vibecheck_result::Evidence::Shown => EvidenceKind::Shown.headline(),
        vibecheck_result::Evidence::NotShown => EvidenceKind::NotShown.headline(),
        vibecheck_result::Evidence::NotSetUp => EvidenceKind::NotSetUp.headline(),
    }
}

/// Invariants 3 and 4: a run that exits 0 or 1 published exactly one new
/// bundle at `--out`, with the matching result. Any other ending, including a
/// crash before the commit point, leaves no new bundle anywhere (an earlier
/// bundle that was never touched is fine). A crash after the commit point may
/// leave the new, complete bundle at `--out`.
fn check_published(ctx: &Ctx, bundles: &[(PathBuf, Vec<u8>)]) -> Result<(), String> {
    let out_file = ctx.out_dir.join(BUNDLE_FILE);
    let mut new_at_out = None;
    for (path, bytes) in bundles {
        if ctx.prior.as_ref() == Some(bytes) {
            if ctx.exit.is_some_and(|c| c <= 1) && *path == out_file {
                return Err("invariant 4: exited 0/1 but --out still holds the old bundle".into());
            }
            continue;
        }
        if *path != out_file {
            return Err(format!(
                "invariant 3: a bundle appeared at {}",
                path.display()
            ));
        }
        new_at_out = Some(bytes);
    }
    match (ctx.exit, new_at_out) {
        (Some(code), Some(bytes)) if code <= 1 => {
            let b = check_authentic(bytes, &ctx.trust)?;
            if (code == 0) != (b.result == Verdict::Pass) {
                return Err(format!(
                    "invariant 4: exited {code} with result {}",
                    b.result.as_str()
                ));
            }
            Ok(())
        }
        (Some(code), None) if code <= 1 => {
            Err(format!("invariant 4: exited {code} with no bundle"))
        }
        (Some(code), Some(_)) => Err(format!("invariant 3/4: exited {code} but left a bundle")),
        _ => Ok(()),
    }
}

/// Invariant 5: each worktree is removed, or its path was reported before the
/// process ended. Without a crash or a fault in git's own worktree commands,
/// it must actually be gone, interrupts included, unless it was kept.
fn check_worktrees(s: &State, ctx: &Ctx) -> Result<(), String> {
    let git_faulted = s.hits.iter().any(|(f, op)| {
        op.starts_with("worktree")
            || matches!(f, Fault::WorktreeAddFails | Fault::WorktreeRemoveFails)
    });
    for wt in &s.worktrees_tried {
        let present = !s.subtree(wt).is_empty() || s.worktrees.contains_key(wt);
        if !present {
            continue;
        }
        let shown = wt.to_string_lossy();
        if !s.stderr.iter().any(|l| l.contains(shown.as_ref())) {
            return Err(format!(
                "invariant 5: worktree {shown} left and never reported"
            ));
        }
        let must_be_gone = ctx.exit.is_some() && !ctx.args.keep_worktree && !git_faulted;
        if must_be_gone {
            return Err(format!(
                "invariant 5: worktree {shown} left behind (exit {:?})",
                ctx.exit
            ));
        }
    }
    Ok(())
}

/// The real `validate` flow, run on the simulated machine with faults off,
/// accepts `--out` exactly when it holds a bundle that says pass.
fn check_validate_agrees(
    w: &World,
    ctx: &Ctx,
    bundles: &[(PathBuf, Vec<u8>)],
) -> Result<(), String> {
    let args = ValidateArgs {
        bundle: ctx.out_dir.clone(),
        commit: ctx.head.clone(),
        trusted_key_files: Vec::new(),
    };
    let accepted = validate::run(w, &args).code == 0;
    let out_file = ctx.out_dir.join(BUNDLE_FILE);
    let passing = bundles.iter().any(|(p, b)| {
        *p == out_file && check_bundle(b, &ctx.trust).is_ok_and(|x| x.result == Verdict::Pass)
    });
    if accepted != passing {
        return Err(format!(
            "validate accepted={accepted}, but a passing bundle at --out={passing}"
        ));
    }
    Ok(())
}

/// Prints what a seed did, for reproducing a failure by hand.
#[allow(clippy::disallowed_macros)] // test-only debugging output
pub fn debug(seed: u64) {
    let mut rng = Rng::new(seed);
    let (_, ctx) = build(&mut rng, seed);
    println!("args: {:?}\nconfig: {:?}", ctx.args, ctx.config);
    match run_seed(seed) {
        Ok(r) => println!("ok: {r:?}"),
        Err(e) => println!("{e}"),
    }
}
