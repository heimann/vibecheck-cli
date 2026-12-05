//! `vibecheck review`'s arguments and everything resolved before the
//! review worktree exists.

use std::path::{Path, PathBuf};

use vibecheck_core::config::{self, Config, CONFIG_FILE};
use vibecheck_core::flow::verify::strip_credentials;
use vibecheck_core::flow::{absolute, internal, Stop};
use vibecheck_core::limits::{MAX_CONFIG_BYTES, MAX_ENV_VALUE_BYTES, MAX_SESSION_BYTES};
use vibecheck_core::time::rfc3339_utc;
use vibecheck_core::traits::World;

use crate::claims::{self, covers, Claim, TreeEntry, CLAIMS_FILE};
use crate::diff::{self, ChangedFile};
use crate::limits::{
    DEFAULT_MAX_MUTANTS, MAX_DIFF_BYTES, MAX_GUIDE_FILE_BYTES, MAX_MUTANTS, MAX_PROMISES_BYTES,
    MAX_REVIEW_SECS, MAX_REVIEW_TOML_BYTES,
};
use crate::record::Guide;
use crate::report::{self, Answer, Reading, ANSWERS_FILE};
use crate::work::{command, sh_quote, Scratch};
use vibecheck_core::evidence::check_guide;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewArgs {
    pub base: String,
    pub head: String,
    pub session: Option<String>,
    pub max_mutants: usize,
    pub reading: Option<PathBuf>,
    /// The reviewing agent's guide to the change, a JSON file.
    pub guide: Option<PathBuf>,
    /// Print what a second reader needs, and stop.
    pub packet: bool,
    pub out: Option<PathBuf>,
    pub keep_worktree: bool,
}

pub fn parse_args(rest: &[String]) -> Result<ReviewArgs, String> {
    let mut a = ReviewArgs {
        base: "main".into(),
        head: "HEAD".into(),
        session: None,
        max_mutants: DEFAULT_MAX_MUTANTS,
        reading: None,
        guide: None,
        packet: false,
        out: None,
        keep_worktree: false,
    };
    let mut it = rest.iter();
    while let Some(arg) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("review: {arg} needs a value"))
        };
        match arg.as_str() {
            "--base" => a.base = value()?,
            "--head" => a.head = value()?,
            "--session" => a.session = Some(value()?),
            "--reading" => a.reading = Some(PathBuf::from(value()?)),
            "--guide" => a.guide = Some(PathBuf::from(value()?)),
            "--out" => a.out = Some(PathBuf::from(value()?)),
            "--max-mutants" => {
                let v = value()?;
                a.max_mutants = v
                    .parse()
                    .ok()
                    .filter(|n| (1..=MAX_MUTANTS).contains(n))
                    .ok_or_else(|| format!("review: --max-mutants must be 1 to {MAX_MUTANTS}"))?;
            }
            "--packet" => a.packet = true,
            "--keep-worktree" => a.keep_worktree = true,
            other => return Err(format!("review: unexpected argument {other:?}")),
        }
    }
    Ok(a)
}

/// Everything known before the worktree exists.
pub struct Plan {
    pub repo: PathBuf,
    pub head: String,
    pub base: String,
    pub tree: String,
    pub repo_url: String,
    pub claims: Vec<Claim>,
    /// `None` when the base has no `claims.toml`.
    pub base_claims: Option<Vec<Claim>>,
    pub tree_entries: Vec<TreeEntry>,
    pub config: Config,
    pub env: Vec<(String, String)>,
    pub files: Vec<ChangedFile>,
    pub answers: Vec<Answer>,
    pub readings: Vec<Reading>,
    /// Checked against this change; signed into every record.
    pub guide: Option<Guide>,
    pub author_session: Option<String>,
    /// The author's attestation bytes, when one is authentic and attests
    /// this tree on this base; copied into each record for readers to check.
    pub author_bundle: Option<Vec<u8>>,
    pub reviewer_session: Option<String>,
    /// The agent's signed-in session (`vibecheck login`), when it has one:
    /// every review record then carries its session block, so readers can
    /// check which session reviewed instead of taking its word.
    pub signed_in: Option<vibecheck_core::session::SignedIn>,
    pub out_dir: PathBuf,
    pub staging: PathBuf,
    pub suffix: String,
    pub started_at: String,
    pub deadline_mono: u64,
}

impl Plan {
    /// The claims the reviewer attacks: those this change adds or rewords,
    /// whose evidence arrives with it, and those it keeps as worded but whose
    /// code it touched, whose passing test says nothing about the new code.
    /// Breaks only ever go in lines this change added, so a kept claim's
    /// breaks all fall in the files the change touched.
    pub fn targets(&self) -> Vec<&Claim> {
        self.claims
            .iter()
            .filter(|c| {
                let before = self.base_claims.iter().flatten().find(|b| b.id == c.id);
                match before {
                    None => true,
                    Some(b) if b.sha256().ok() != c.sha256().ok() => true,
                    Some(_) => !self.touched(c).is_empty(),
                }
            })
            .collect()
    }

    /// Files this change touched that the claim depends on, its test files
    /// left out, as `verify` counts them for a kept claim.
    pub fn touched(&self, claim: &Claim) -> Vec<&str> {
        self.files
            .iter()
            .map(|f| f.path.as_str())
            .filter(|p| covers(claim, p) && !claim.files().iter().any(|t| t == p))
            .collect()
    }

    /// Whether the base already had this claim, worded the same.
    pub fn kept(&self, claim: &Claim) -> bool {
        self.base_claims
            .iter()
            .flatten()
            .any(|b| b.id == claim.id && b.sha256().ok() == claim.sha256().ok())
    }

    /// The test files of a kept claim that this change edited. Its sentence
    /// still promises what the base's test checked, so the edited test is
    /// not what the claim was shown by, and may be a weaker one.
    pub fn edited_tests<'a>(&self, claim: &'a Claim) -> Vec<&'a str> {
        if !self.kept(claim) {
            return Vec::new();
        }
        claim
            .files()
            .iter()
            .map(String::as_str)
            .filter(|t| self.files.iter().any(|f| f.path == *t))
            .collect()
    }

    /// True unless both sessions are known and differ.
    pub fn same_session(&self) -> bool {
        match (&self.author_session, &self.reviewer_session) {
            (Some(a), Some(r)) => a == r,
            _ => true,
        }
    }
}

pub fn timestamp(w: &World) -> Result<String, Stop> {
    rfc3339_utc(w.clock.now_unix_ms())
        .ok_or_else(|| Stop::Internal("the system clock reads past year 9999".into()))
}

pub fn plan(w: &World, args: &ReviewArgs, s: &mut Scratch, suffix: &str) -> Result<Plan, Stop> {
    let started_at = timestamp(w)?;
    let cwd = w.fs.current_dir().map_err(internal)?;
    let repo = w.git.repo_root(&cwd).map_err(Stop::Usage)?;
    let head = resolve(w, &repo, &args.head, "--head")?;
    let base_tip = resolve(w, &repo, &args.base, "--base")?;
    let base = w
        .git
        .merge_base(&repo, &base_tip, &head)
        .map_err(internal)?
        .ok_or_else(|| {
            Stop::Usage(format!(
                "{} and {} have no merge-base",
                args.base, args.head
            ))
        })?;
    let tree = w.git.tree_of(&repo, &head).map_err(internal)?;
    let config_bytes = show(w, s, &repo, &head, CONFIG_FILE)?
        .ok_or_else(|| Stop::Usage(format!("{CONFIG_FILE} is missing at {head}")))?;
    if config_bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(Stop::Usage(format!("{CONFIG_FILE} is too large")));
    }
    let config = config::parse(&config_bytes).map_err(Stop::Usage)?;
    let env = child_env(w, &config)?;
    let claims = read_claims(w, s, &repo, &head)?.unwrap_or_default();
    let base_claims = read_claims(w, s, &repo, &base)?;
    let listing = w.git.ls_tree(&repo, &head).map_err(internal)?;
    let tree_entries = claims::parse_ls_tree(&listing).map_err(internal)?;
    let diff_text = command(w, s, &repo, &diff::command(&base, &head))?;
    let files = diff::parse(&String::from_utf8_lossy(&diff_text)).map_err(internal)?;
    let answers = match show(w, s, &repo, &head, ANSWERS_FILE)? {
        Some(b) => report::parse_answers(&b).map_err(Stop::Usage)?,
        None => Vec::new(),
    };
    let (out_dir, staging) = out_paths(w, args, &cwd, &repo, &head, suffix)?;
    let repo_url = w
        .git
        .remote_url(&repo)
        .map_err(internal)?
        .map(|u| strip_credentials(&u))
        .unwrap_or_default();
    let signed_in = signed_in(w, &started_at)?;
    let (author_session, author_bundle) = author(w, s, &repo, &head, &tree, &base);
    Ok(Plan {
        author_session,
        author_bundle,
        reviewer_session: reviewer_session(w, args, signed_in.as_ref())?,
        guide: None,
        signed_in,
        deadline_mono: w
            .clock
            .monotonic_ms()
            .saturating_add(MAX_REVIEW_SECS * 1000),
        repo,
        head,
        base,
        tree,
        repo_url,
        claims,
        base_claims,
        tree_entries,
        config,
        env,
        files,
        answers,
        readings: readings(w, &cwd, args)?,
        out_dir,
        staging,
        suffix: suffix.to_string(),
        started_at,
    })
}

/// Where the review goes, and the staging dir beside it; both must be ignored.
fn out_paths(
    w: &World,
    args: &ReviewArgs,
    cwd: &Path,
    repo: &Path,
    head: &str,
    suffix: &str,
) -> Result<(PathBuf, PathBuf), Stop> {
    let out_dir = match &args.out {
        Some(p) => absolute(cwd, p)?,
        None => repo.join(".vibecheck").join("review").join(head),
    };
    let parent = out_dir
        .parent()
        .ok_or_else(|| Stop::Usage("--out must not be the filesystem root".into()))?;
    let staging = parent.join(format!(".review-staging-{suffix}"));
    for path in [&out_dir, &staging] {
        if path.starts_with(repo) && !w.git.is_ignored(repo, path).map_err(internal)? {
            return Err(Stop::Usage(format!(
                "{} is not gitignored; ignore .vibecheck/ (vibecheck init does this)",
                path.display()
            )));
        }
    }
    Ok((out_dir, staging))
}

fn resolve(w: &World, repo: &Path, rev: &str, flag: &str) -> Result<String, Stop> {
    w.git
        .resolve_commit(repo, rev)
        .map_err(internal)?
        .ok_or_else(|| Stop::Usage(format!("{flag} {rev:?} does not name a commit")))
}

/// A file's bytes at a commit, or `None` when the commit has no such file.
pub fn show(
    w: &World,
    s: &mut Scratch,
    repo: &Path,
    rev: &str,
    path: &str,
) -> Result<Option<Vec<u8>>, Stop> {
    let q = sh_quote(path);
    let listed = command(
        w,
        s,
        repo,
        &format!("git ls-tree --name-only -z {rev} -- {q}"),
    )?;
    if listed.is_empty() {
        return Ok(None);
    }
    let bytes = command(
        w,
        s,
        repo,
        &format!("git show {}", sh_quote(&format!("{rev}:{path}"))),
    )?;
    if bytes.len() as u64 > MAX_DIFF_BYTES {
        return Err(Stop::Usage(format!("{path} at {rev} is too large")));
    }
    Ok(Some(bytes))
}

fn read_claims(
    w: &World,
    s: &mut Scratch,
    repo: &Path,
    rev: &str,
) -> Result<Option<Vec<Claim>>, Stop> {
    match show(w, s, repo, rev, CLAIMS_FILE)? {
        Some(b) if b.len() as u64 <= MAX_PROMISES_BYTES => claims::parse(&b)
            .map(Some)
            .map_err(|e| Stop::Usage(format!("at {rev}: {e}"))),
        Some(_) => Err(Stop::Usage(format!("{CLAIMS_FILE} at {rev} is too large"))),
        None => Ok(None),
    }
}

fn readings(w: &World, cwd: &Path, args: &ReviewArgs) -> Result<Vec<Reading>, Stop> {
    let Some(path) = &args.reading else {
        return Ok(Vec::new());
    };
    let path = absolute(cwd, path)?;
    let bytes =
        w.fs.read(&path, MAX_REVIEW_TOML_BYTES)
            .map_err(|e| Stop::Usage(format!("{}: {e}", path.display())))?;
    report::parse_readings(&bytes).map_err(Stop::Usage)
}

/// The `--guide` file, refused from the author's own session, checked for
/// shape (`evidence::check_guide`) and against this change: each stop in a
/// file it touched and still has, within that file's lines at the head,
/// naming only claims the head defines. Read once the plan is made.
pub fn guide(
    w: &World,
    s: &mut Scratch,
    args: &ReviewArgs,
    p: &Plan,
) -> Result<Option<Guide>, Stop> {
    let Some(path) = &args.guide else {
        return Ok(None);
    };
    let bad = |e: String| Stop::Usage(format!("--guide {}: {e}", path.display()));
    if p.author_session.is_some() && p.author_session == p.reviewer_session {
        return Err(bad(
            "this review runs in the author's own session; the guide must come from someone else"
                .into(),
        ));
    }
    let file = absolute(&w.fs.current_dir().map_err(internal)?, path)?;
    let bytes =
        w.fs.read(&file, MAX_GUIDE_FILE_BYTES)
            .map_err(|e| bad(e.to_string()))?;
    let g: Guide = serde_json::from_slice(&bytes).map_err(|e| bad(e.to_string()))?;
    check_guide(&g).map_err(bad)?;
    for st in &g.stops {
        if !p.files.iter().any(|f| f.path == st.path) {
            return Err(bad(format!(
                "{} is not a file this change touched",
                st.path
            )));
        }
        let lines = match show(w, s, &p.repo, &p.head, &st.path)? {
            Some(b) => String::from_utf8_lossy(&b).lines().count() as u64,
            None => return Err(bad(format!("{} is not in the reviewed commit", st.path))),
        };
        if st.end_line > lines {
            return Err(bad(format!(
                "{} has {lines} lines at the reviewed commit, not {}",
                st.path, st.end_line
            )));
        }
        if let Some(id) = st
            .claims
            .iter()
            .find(|id| !p.claims.iter().any(|c| &c.id == *id))
        {
            return Err(bad(format!(
                "{CLAIMS_FILE} at the reviewed commit has no claim {id}"
            )));
        }
    }
    Ok(Some(g))
}

/// Only the variables the config lets checks see reach the tests.
fn child_env(w: &World, config: &Config) -> Result<Vec<(String, String)>, Stop> {
    let mut env = Vec::new();
    for name in &config.env_pass {
        if let Some(value) = w.proc.env_var(name) {
            if value.len() > MAX_ENV_VALUE_BYTES {
                return Err(Stop::Usage(format!("${name} is too long")));
            }
            env.push((name.clone(), value));
        }
    }
    Ok(env)
}

/// The author's session as `vibecheck verify` recorded it for this tree.
/// The bundle sits under the commit verify ran on, which may be an ancestor
/// of `head` (verify commits its proof on top, without changing the tree).
/// Self-reported there too; unknown when there is no bundle. The bundle's
/// bytes come too when it is authentic and its base is the review's, so a
/// reader can check its session block.
fn author(
    w: &World,
    s: &mut Scratch,
    repo: &Path,
    head: &str,
    tree: &str,
    base: &str,
) -> (Option<String>, Option<Vec<u8>>) {
    let Ok(listed) = command(w, s, repo, &format!("git rev-list --max-count=20 {head}")) else {
        return (None, None);
    };
    for commit in String::from_utf8_lossy(&listed).lines() {
        let path = repo
            .join(".vibecheck/out")
            .join(commit)
            .join("attestation.json");
        let Ok(bytes) = w.fs.read(&path, 16 * 1024 * 1024) else {
            continue;
        };
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return (None, None);
        };
        if value["subject"]["tree_hash"].as_str() == Some(tree) {
            // A signed-in verify names its ledger-issued session there.
            let issued = value["session"]["statement"]["session_id"].as_str();
            let session = issued
                .or(value["agent"]["session"].as_str())
                .map(str::to_string);
            let trust = vibecheck_core::keys::Trust::default();
            let attach = value["subject"]["base_commit"].as_str() == Some(base)
                && vibecheck_core::validate::check_authentic(&bytes, &trust).is_ok();
            return (session, attach.then_some(bytes));
        }
    }
    (None, None)
}

/// The agent's `vibecheck login` session, unless its key is the producer's
/// own (a session key must never be the producer key).
fn signed_in(w: &World, now: &str) -> Result<Option<vibecheck_core::session::SignedIn>, Stop> {
    let (key, _) = vibecheck_core::flow::ensure_signing_key(w)?;
    let producer = vibecheck_core::keys::key_id(&key.verifying_key());
    Ok(vibecheck_core::flow::login::current_session(w, now)?
        .filter(|(st, _)| st.key_id != producer))
}

/// The signed-in session's id when there is one: a review must name the
/// session that signs it, so a different `--session` is refused rather than
/// written. Otherwise the self-reported `--session` or `$VIBECHECK_SESSION`.
fn reviewer_session(
    w: &World,
    args: &ReviewArgs,
    signed_in: Option<&vibecheck_core::session::SignedIn>,
) -> Result<Option<String>, Stop> {
    let typed = args
        .session
        .clone()
        .or_else(|| w.proc.env_var("VIBECHECK_SESSION"));
    if let Some((st, _)) = signed_in {
        if typed.as_ref().is_some_and(|t| *t != st.session_id) {
            return Err(Stop::Usage(format!(
                "signed in as session {}, so the review cannot name another session; drop --session or log out",
                st.session_id
            )));
        }
        return Ok(Some(st.session_id.clone()));
    }
    let session = typed;
    if let Some(s) = &session {
        if s.is_empty() || s.len() > MAX_SESSION_BYTES || s.chars().any(char::is_control) {
            return Err(Stop::Usage(format!(
                "session id must be 1 to {MAX_SESSION_BYTES} bytes, no control characters"
            )));
        }
    }
    Ok(session)
}
