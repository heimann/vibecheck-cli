//! Parses and bounds-checks `claims.toml` (contract 1), and compares the
//! claims at the base with those at the new code.
//!
//! A claim is one plain sentence about what the system does, what it
//! depends on, and optionally a test the agent's own run checks it with.
//! Unknown keys are errors, as in `vibecheck.toml`.

use serde::{Deserialize, Serialize};

use crate::bundle::canonical_bytes;
use crate::config::check_id;
use crate::digest::is_lower_hex;
use crate::digest::sha256_hex;
use crate::limits::{
    DEFAULT_PROMISE_TIMEOUT_SECS, MAX_CLAIMS, MAX_CLAIMS_BYTES, MAX_COMMAND_BYTES, MAX_DEPENDS_ON,
    MAX_FAILS_WITH_BYTES, MAX_ID_BYTES, MAX_MIN_OBSERVATIONS, MAX_PATH_BYTES, MAX_PROMISE_FILES,
    MAX_SAYS_BYTES, MAX_TIMEOUT_SECS, MIN_FAILS_WITH_BYTES,
};

pub const CLAIMS_FILE: &str = "claims.toml";

/// Step ids and log paths for claim runs, derived like those of checks so
/// a bundle cannot point validate outside its own `logs/` directory.
pub fn base_setup_id(index: usize) -> String {
    format!("base-setup-{}", index + 1)
}

pub fn base_setup_log_path(index: usize) -> String {
    format!("logs/base/setup/{}.log", index + 1)
}

pub fn before_log_path(id: &str) -> String {
    format!("logs/claims/before/{id}.log")
}

pub fn after_log_path(id: &str) -> String {
    format!("logs/claims/after/{id}.log")
}

/// Setup in the copy of an edited-only test's origin (see `bundle::Origin`).
pub fn origin_setup_id(index: usize) -> String {
    format!("origin-setup-{}", index + 1)
}

pub fn origin_setup_log_path(commit: &str, index: usize) -> String {
    format!("logs/origin/{commit}/setup/{}.log", index + 1)
}

pub fn origin_before_log_path(id: &str) -> String {
    format!("logs/claims/origin/{id}.log")
}

pub fn old_test_log_path(id: &str) -> String {
    format!("logs/claims/old-test/{id}.log")
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClaims {
    version: i64,
    #[serde(default)]
    claim: Vec<RawClaim>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawClaim {
    id: String,
    says: String,
    depends_on: Option<Vec<String>>,
    #[serde(default)]
    needs: Vec<String>,
    required_strength: Option<Strength>,
    test: Option<RawTest>,
    runtime: Option<RawRuntime>,
    review: Option<ClaimReview>,
    compare: Option<ClaimCompare>,
    proof: Option<RawProof>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRuntime {
    probes: Vec<String>,
    min_observations: u64,
    environment: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawProof {
    #[serde(rename = "crate")]
    crate_path: String,
    functions: Vec<String>,
    statement_sha256: Option<String>,
    #[serde(default)]
    assumes: Vec<String>,
}

/// `[claim.runtime]`: what the running app must report (contract 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClaimRuntime {
    pub probes: Vec<String>,
    pub min_observations: u64,
    pub environment: String,
}

/// `[claim.review]`: where the reviewer may break code on purpose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimReview {
    pub mutate: Vec<String>,
}

/// `[claim.compare]`: the categories old and new code may differ in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimCompare {
    pub declared: Vec<String>,
}

/// `[claim.proof]` (contract 5). `statement_sha256` is a person's pin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClaimProof {
    #[serde(rename = "crate")]
    pub crate_path: String,
    pub functions: Vec<String>,
    pub statement_sha256: Option<String>,
    pub assumes: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTest {
    run: String,
    #[serde(default)]
    files: Vec<String>,
    fails_with: Option<String>,
    #[serde(default)]
    already_true: bool,
    timeout_secs: Option<u64>,
    kind: Option<TestKind>,
}

/// Strength labels (contract 1), in plain words in `plain()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strength {
    Checked,
    Shown,
    ShownBroadly,
    Reviewed,
    Proved,
    Observed,
    /// vibecheck's own servers tried it from outside (kind `probe`).
    Probed,
}

impl Strength {
    pub fn as_str(self) -> &'static str {
        match self {
            Strength::Checked => "checked",
            Strength::Shown => "shown",
            Strength::ShownBroadly => "shown_broadly",
            Strength::Reviewed => "reviewed",
            Strength::Proved => "proved",
            Strength::Observed => "observed",
            Strength::Probed => "probed",
        }
    }

    pub fn plain(self) -> &'static str {
        match self {
            Strength::Checked => "a test passes on this code",
            Strength::Shown => "its test failed on the old code and passes on the new",
            Strength::ShownBroadly => "it held across many generated inputs",
            Strength::Reviewed => {
                "a second agent changed the code on purpose and the evidence caught every change"
            }
            Strength::Proved => "a proof checker accepted it (self-declared)",
            Strength::Observed => "the running app was watched and it held",
            Strength::Probed => {
                "vibecheck's own servers tried it from outside, as a user or attacker would, and it held"
            }
        }
    }

    /// Whether evidence carrying `self` meets a requirement of `required`.
    /// `checked < shown < shown_broadly`; the others stand alone.
    pub fn meets(self, required: Strength) -> bool {
        let ladder = |s: Strength| match s {
            Strength::Checked => Some(0),
            Strength::Shown => Some(1),
            Strength::ShownBroadly => Some(2),
            _ => None,
        };
        match (ladder(self), ladder(required)) {
            (Some(a), Some(b)) => a >= b,
            _ => self == required,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestKind {
    Test,
    Simulation,
    Proof,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClaimTest {
    pub run: String,
    /// Copied into the base copy before the test runs there.
    pub files: Vec<String>,
    /// Text the old-code log must contain, so a crash does not count as the
    /// change being shown. `None` only when `already_true`.
    pub fails_with: Option<String>,
    pub already_true: bool,
    pub timeout_secs: u64,
    pub kind: TestKind,
}

/// One claim with every default filled in. Its canonical JSON is what
/// `claim_sha256` hashes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Claim {
    pub id: String,
    pub says: String,
    pub depends_on: Vec<String>,
    pub needs: Vec<String>,
    pub required_strength: Strength,
    pub test: Option<ClaimTest>,
    /// Optional tables, part of `claim_sha256` only when present, so
    /// claims without them hash as before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime: Option<ClaimRuntime>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ClaimReview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub compare: Option<ClaimCompare>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proof: Option<ClaimProof>,
}

impl Claim {
    /// The test's files, or none for a claim without a test.
    pub fn files(&self) -> &[String] {
        self.test
            .as_ref()
            .map(|t| t.files.as_slice())
            .unwrap_or_default()
    }

    pub fn fails_with(&self) -> Option<&str> {
        self.test.as_ref().and_then(|t| t.fails_with.as_deref())
    }

    /// The test command; empty for a claim without a test, which `compare`
    /// never puts in `new` or `kept`.
    pub fn run(&self) -> &str {
        self.test.as_ref().map_or("", |t| t.run.as_str())
    }

    pub fn timeout_ms(&self) -> u64 {
        self.test.as_ref().map_or(0, |t| t.timeout_secs * 1000)
    }

    /// The contract's `claim_sha256`.
    pub fn sha256(&self) -> Result<String, String> {
        let value = serde_json::to_value(self).map_err(|e| e.to_string())?;
        Ok(sha256_hex(&canonical_bytes(&value)?))
    }

    /// The author narrowed what the claim depends on, which is their say-so.
    pub fn narrowed(&self) -> bool {
        self.depends_on != ["**"]
    }
}

pub fn parse(bytes: &[u8]) -> Result<Vec<Claim>, String> {
    if bytes.len() as u64 > MAX_CLAIMS_BYTES {
        return Err(format!(
            "{CLAIMS_FILE} is larger than {MAX_CLAIMS_BYTES} bytes"
        ));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| format!("{CLAIMS_FILE} is not UTF-8"))?;
    let raw: RawClaims = toml::from_str(text).map_err(|e| format!("{CLAIMS_FILE}: {e}"))?;
    if raw.version != 0 {
        return Err(format!(
            "{CLAIMS_FILE}: version must be 0, found {}",
            raw.version
        ));
    }
    if raw.claim.len() > MAX_CLAIMS {
        return Err(format!("{CLAIMS_FILE} lists more than {MAX_CLAIMS} claims"));
    }
    let mut out: Vec<Claim> = Vec::with_capacity(raw.claim.len());
    for c in raw.claim {
        let claim = convert(c)?;
        if out.iter().any(|o| o.id == claim.id) {
            return Err(format!(
                "{CLAIMS_FILE}: claim id {:?} is used twice",
                claim.id
            ));
        }
        out.push(claim);
    }
    for c in &out {
        for n in &c.needs {
            if n == &c.id || !out.iter().any(|o| &o.id == n) {
                return Err(format!(
                    "{CLAIMS_FILE}: {}: needs {n:?}, which is not another claim in the file",
                    c.id
                ));
            }
        }
    }
    Ok(out)
}

fn convert(c: RawClaim) -> Result<Claim, String> {
    check_id(&c.id).map_err(|e| format!("{CLAIMS_FILE}: {e}"))?;
    let id = c.id.clone();
    let says = c.says.trim();
    if says.is_empty() || says.len() > MAX_SAYS_BYTES || says.chars().any(char::is_control) {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: says must be one line of 1 to {MAX_SAYS_BYTES} bytes"
        ));
    }
    let depends_on = c.depends_on.unwrap_or_else(|| vec!["**".to_string()]);
    if depends_on.is_empty() || depends_on.len() > MAX_DEPENDS_ON {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: depends_on must list 1 to {MAX_DEPENDS_ON} paths"
        ));
    }
    for d in &depends_on {
        if d != "**" {
            check_path(&id, d, true)?;
        }
    }
    for n in &c.needs {
        check_id(n).map_err(|e| format!("{CLAIMS_FILE}: {id}: {e}"))?;
    }
    let test = c.test.map(|t| convert_test(&id, t)).transpose()?;
    let runtime = c.runtime.map(|r| convert_runtime(&id, r)).transpose()?;
    if let Some(r) = &c.review {
        check_list(&id, "review.mutate", &r.mutate)?;
        for m in &r.mutate {
            check_path(&id, m, true)?;
        }
    }
    if let Some(cmp) = &c.compare {
        check_list(&id, "compare.declared", &cmp.declared)?;
        for d in &cmp.declared {
            check_word(&id, "compare.declared", d)?;
        }
    }
    let proof = c
        .proof
        .map(|p| convert_proof(&id, p, &depends_on))
        .transpose()?;
    Ok(Claim {
        says: says.to_string(),
        id,
        depends_on,
        needs: c.needs,
        required_strength: c.required_strength.unwrap_or(Strength::Checked),
        test,
        runtime,
        review: c.review,
        compare: c.compare,
        proof,
    })
}

/// 1 to `MAX_DEPENDS_ON` distinct entries.
fn check_list(id: &str, what: &str, list: &[String]) -> Result<(), String> {
    if list.is_empty() || list.len() > MAX_DEPENDS_ON {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: {what} must list 1 to {MAX_DEPENDS_ON} entries"
        ));
    }
    for (i, x) in list.iter().enumerate() {
        if list[..i].contains(x) {
            return Err(format!("{CLAIMS_FILE}: {id}: {what} lists {x:?} twice"));
        }
    }
    Ok(())
}

/// A name such as a probe, an environment or a category: lowercase
/// letters, digits, `_`, `-`, `.`, `:`, at most `MAX_ID_BYTES`.
fn check_word(id: &str, what: &str, w: &str) -> Result<(), String> {
    let ok = !w.is_empty()
        && w.len() <= MAX_ID_BYTES
        && w.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.' | b':')
        });
    if !ok {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: {what} entry {w:?} must be 1 to {MAX_ID_BYTES} bytes of \
             lowercase letters, digits, _, -, . or :"
        ));
    }
    Ok(())
}

fn convert_runtime(id: &str, r: RawRuntime) -> Result<ClaimRuntime, String> {
    check_list(id, "runtime.probes", &r.probes)?;
    for p in &r.probes {
        check_word(id, "runtime.probes", p)?;
    }
    if r.min_observations == 0 || r.min_observations > MAX_MIN_OBSERVATIONS {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: runtime.min_observations must be 1 to {MAX_MIN_OBSERVATIONS}"
        ));
    }
    let environment = r.environment.unwrap_or_else(|| "production".to_string());
    check_word(id, "runtime.environment", &environment)?;
    Ok(ClaimRuntime {
        probes: r.probes,
        min_observations: r.min_observations,
        environment,
    })
}

fn convert_proof(id: &str, p: RawProof, depends_on: &[String]) -> Result<ClaimProof, String> {
    check_path(id, &p.crate_path, false)?;
    // Any edit to proved code must make the proof stale.
    let whole = format!("{}/**", p.crate_path);
    if !depends_on
        .iter()
        .any(|d| d == "**" || *d == p.crate_path || *d == whole)
    {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: a proof claim's depends_on must cover its whole crate: \
             add \"{whole}\""
        ));
    }
    check_list(id, "proof.functions", &p.functions)?;
    for f in &p.functions {
        let ok = f.len() <= MAX_SAYS_BYTES
            && f.split("::").all(|s| {
                !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            });
        if !ok {
            return Err(format!(
                "{CLAIMS_FILE}: {id}: proof.functions entry {f:?} is not a Rust path"
            ));
        }
    }
    if let Some(h) = &p.statement_sha256 {
        if !is_lower_hex(h, 64) {
            return Err(format!(
                "{CLAIMS_FILE}: {id}: proof.statement_sha256 must be a SHA-256 hex digest"
            ));
        }
    }
    if p.assumes.len() > MAX_DEPENDS_ON {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: proof.assumes lists more than {MAX_DEPENDS_ON} lines"
        ));
    }
    for a in &p.assumes {
        if a.trim().is_empty() || a.len() > MAX_SAYS_BYTES || a.chars().any(char::is_control) {
            return Err(format!(
                "{CLAIMS_FILE}: {id}: each proof.assumes line must be 1 to {MAX_SAYS_BYTES} bytes"
            ));
        }
    }
    Ok(ClaimProof {
        crate_path: p.crate_path,
        functions: p.functions,
        statement_sha256: p.statement_sha256,
        assumes: p.assumes,
    })
}

fn convert_test(id: &str, t: RawTest) -> Result<ClaimTest, String> {
    if t.run.trim().is_empty() || t.run.len() > MAX_COMMAND_BYTES || t.run.contains('\0') {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: test.run must be 1 to {MAX_COMMAND_BYTES} bytes with no NUL"
        ));
    }
    // An already_true test never runs on the old code, so nothing is copied.
    if (t.files.is_empty() && !t.already_true) || t.files.len() > MAX_PROMISE_FILES {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: test.files must list 1 to {MAX_PROMISE_FILES} test files \
             (it may be empty only when already_true)"
        ));
    }
    for (i, f) in t.files.iter().enumerate() {
        check_path(id, f, false)?;
        if t.files[..i].contains(f) {
            return Err(format!("{CLAIMS_FILE}: {id}: {f} is listed twice"));
        }
    }
    match (&t.fails_with, t.already_true) {
        // An already_true claim's fails_with is used only when a later change
        // edits its test and touches its code: the edited test then runs on
        // the old code, so it needs files to copy there.
        (Some(_), true) if t.files.is_empty() => {
            return Err(format!(
                "{CLAIMS_FILE}: {id}: an already_true claim's fails_with is used only to run its \
                 edited test on the old code, so it needs test.files"
            ))
        }
        (None, false) => {
            return Err(format!(
                "{CLAIMS_FILE}: {id}: test.fails_with is required: text the test prints when an \
                 assertion fails, such as \"AssertionError\", so a crash on the old code does \
                 not count as the change being shown"
            ))
        }
        (Some(f), _) => {
            let trimmed = f.trim();
            if trimmed.len() < MIN_FAILS_WITH_BYTES
                || f.len() > MAX_FAILS_WITH_BYTES
                || f.contains('\n')
                || trimmed != f
            {
                return Err(format!(
                    "{CLAIMS_FILE}: {id}: fails_with must be one line of {MIN_FAILS_WITH_BYTES} \
                     to {MAX_FAILS_WITH_BYTES} bytes, without leading or trailing spaces"
                ));
            }
        }
        (None, true) => {}
    }
    let secs = t.timeout_secs.unwrap_or(DEFAULT_PROMISE_TIMEOUT_SECS);
    if secs == 0 || secs > MAX_TIMEOUT_SECS {
        return Err(format!(
            "{CLAIMS_FILE}: {id}: timeout_secs must be 1 to {MAX_TIMEOUT_SECS}"
        ));
    }
    Ok(ClaimTest {
        run: t.run,
        files: t.files,
        fails_with: t.fails_with,
        already_true: t.already_true,
        timeout_secs: secs,
        kind: t.kind.unwrap_or(TestKind::Test),
    })
}

/// A plain relative path inside the tree, never in `.git` or `.vibecheck`
/// (which the attested tree leaves out). `glob` allows `*` and `?`.
fn check_path(id: &str, f: &str, glob: bool) -> Result<(), String> {
    if !is_plain_path(f, glob) {
        return Err(format!("{CLAIMS_FILE}: {id}: invalid path {f:?}"));
    }
    Ok(())
}

/// The rule `check_path` applies, for other files that list paths.
pub fn is_plain_path(f: &str, glob: bool) -> bool {
    let segments_ok = f.split('/').all(|s| !s.is_empty() && s != "." && s != "..");
    let first = f.split('/').next().unwrap_or_default();
    let chars_ok = f.bytes().all(|b| {
        b > b' '
            && b != b'\\'
            && b < 0x7f
            && !matches!(b, b'[' | b']')
            && (glob || !matches!(b, b'*' | b'?'))
    });
    !(f.is_empty()
        || f.len() > MAX_PATH_BYTES
        || !segments_ok
        || !chars_ok
        || f.starts_with(':')
        || first == ".git"
        || first == ".vibecheck")
}

/// One tracked file, from `git ls-tree -r -z --full-tree`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeEntry {
    pub mode: String,
    pub oid: String,
    pub path: String,
}

/// Parses `git ls-tree -r -z --full-tree` output: `<mode> <type> <oid>\t<path>\0`.
pub fn parse_ls_tree(output: &[u8]) -> Result<Vec<TreeEntry>, String> {
    let text = std::str::from_utf8(output).map_err(|_| "git ls-tree output is not UTF-8")?;
    let mut out = Vec::new();
    for rec in text.split('\0').filter(|r| !r.is_empty()) {
        let (meta, path) = rec
            .split_once('\t')
            .ok_or_else(|| format!("unexpected git ls-tree record {rec:?}"))?;
        let f: Vec<&str> = meta.split(' ').collect();
        if f.len() != 3 || path.is_empty() {
            return Err(format!("unexpected git ls-tree record {rec:?}"));
        }
        out.push(TreeEntry {
            mode: f[0].to_string(),
            oid: f[2].to_string(),
            path: path.to_string(),
        });
    }
    Ok(out)
}

/// Whether `path` matches one `depends_on` pattern: `**` is any number of
/// directories, `*` and `?` stay inside one name, and a pattern without
/// wildcards also matches everything under it, as a git pathspec does.
pub fn path_matches(pattern: &str, path: &str) -> bool {
    if !pattern.contains(['*', '?']) {
        return path == pattern || path.starts_with(&format!("{pattern}/"));
    }
    let ps: Vec<&str> = pattern.split('/').collect();
    let ss: Vec<&str> = path.split('/').collect();
    // reach[i][j]: the first i pattern segments match the first j path segments.
    let mut reach = vec![vec![false; ss.len() + 1]; ps.len() + 1];
    reach[0][0] = true;
    for i in 0..ps.len() {
        for j in 0..=ss.len() {
            if !reach[i][j] {
                continue;
            }
            if ps[i] == "**" {
                reach[i + 1][j..].fill(true);
            } else if j < ss.len() && name_matches(ps[i], ss[j]) {
                reach[i + 1][j + 1] = true;
            }
        }
    }
    reach[ps.len()][ss.len()]
}

/// `*` and `?` within one path name.
fn name_matches(pattern: &str, name: &str) -> bool {
    let (p, n) = (pattern.as_bytes(), name.as_bytes());
    let mut reach = vec![vec![false; n.len() + 1]; p.len() + 1];
    reach[0][0] = true;
    for i in 0..p.len() {
        for j in 0..=n.len() {
            if !reach[i][j] {
                continue;
            }
            match p[i] {
                b'*' => {
                    reach[i + 1][j..].fill(true);
                }
                b'?' if j < n.len() => reach[i + 1][j + 1] = true,
                c if j < n.len() && n[j] == c => reach[i + 1][j + 1] = true,
                _ => {}
            }
        }
    }
    reach[p.len()][n.len()]
}

/// The contract's `deps_sha256`: one line `<mode> <oid> <path>` per tracked
/// file the claim depends on or tests with, sorted by path, `.vibecheck/` left out.
pub fn deps_sha256(claim: &Claim, tree: &[TreeEntry]) -> String {
    let mut lines: Vec<String> = tree
        .iter()
        .filter(|e| !e.path.starts_with(".vibecheck/"))
        .filter(|e| {
            claim
                .depends_on
                .iter()
                .any(|d| d == "**" || path_matches(d, &e.path))
                || claim.files().contains(&e.path)
        })
        .map(|e| format!("{} {} {}\n", e.mode, e.oid, e.path))
        .collect();
    lines.sort_by(|a, b| {
        let pa = a.splitn(3, ' ').nth(2).unwrap_or_default();
        let pb = b.splitn(3, ' ').nth(2).unwrap_or_default();
        pa.as_bytes().cmp(pb.as_bytes())
    });
    sha256_hex(lines.concat().as_bytes())
}

/// How the claims at the new code relate to those at the base, as far as
/// the agent's own run is concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comparison {
    /// In the new code only, with a test, not `already_true`: each must fail before.
    pub new: Vec<Claim>,
    /// With a test, in both, or new and `already_true`: each must pass now.
    pub kept: Vec<Kept>,
    /// At the base only.
    pub removed: Vec<Claim>,
    /// Claims with no test; the run does not check them (other evidence does).
    pub untested: Vec<Claim>,
    /// Untested claims this change added or whose definition it changed,
    /// with what changed in plain words, so they are flagged like the rest.
    pub untested_changes: Vec<(Claim, Vec<String>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub claim: Claim,
    /// Added in this change as already true.
    pub added: bool,
    /// What changed since the base, in plain words; empty when nothing did.
    pub changes: Vec<String>,
    /// The claim as it was at the base, when this change edited its test
    /// (its command, its files list, or a file on it). Its old test must
    /// also pass on the new code, so weakening a test cannot hide a break.
    pub old_test: Option<Claim>,
    /// Files this change touched that the claim depends on, its own test
    /// files left out. Its test passing says nothing about new code there.
    pub touched: Vec<String>,
}

/// `changed_paths` are the files the change touches, to flag a kept claim
/// whose test files were edited.
pub fn compare(base: &[Claim], head: &[Claim], changed_paths: &[String]) -> Comparison {
    let mut c = Comparison {
        new: Vec::new(),
        kept: Vec::new(),
        removed: Vec::new(),
        untested: Vec::new(),
        untested_changes: Vec::new(),
    };
    for p in head {
        let Some(test) = &p.test else {
            let changed = match base.iter().find(|b| b.id == p.id) {
                None => vec!["added with no test, so this run does not check it".to_string()],
                Some(b) if b != p => changes(b, p, changed_paths),
                Some(_) => Vec::new(),
            };
            if !changed.is_empty() {
                c.untested_changes.push((p.clone(), changed));
            }
            c.untested.push(p.clone());
            continue;
        };
        match base.iter().find(|b| b.id == p.id) {
            None if test.already_true => c.kept.push(Kept {
                claim: p.clone(),
                added: true,
                changes: Vec::new(),
                old_test: None,
                touched: touched(p, changed_paths),
            }),
            None => c.new.push(p.clone()),
            Some(b) => c.kept.push(Kept {
                claim: p.clone(),
                added: false,
                changes: changes(b, p, changed_paths),
                old_test: test_edited(b, p, changed_paths).then(|| b.clone()),
                touched: touched(p, changed_paths),
            }),
        }
    }
    for b in base {
        if !head.iter().any(|p| p.id == b.id) {
            c.removed.push(b.clone());
        }
    }
    c
}

fn touched(claim: &Claim, changed_paths: &[String]) -> Vec<String> {
    changed_paths
        .iter()
        .filter(|p| !claim.files().contains(p))
        .filter(|p| {
            claim
                .depends_on
                .iter()
                .any(|d| d == "**" || path_matches(d, p))
        })
        .cloned()
        .collect()
}

/// The base claim has a test, and the change altered it: the command, the
/// files list, or any file the base test used.
fn test_edited(base: &Claim, head: &Claim, changed_paths: &[String]) -> bool {
    let Some(old) = &base.test else {
        return false;
    };
    head.test.as_ref().map(|t| (&t.run, &t.files)) != Some((&old.run, &old.files))
        || old.files.iter().any(|f| changed_paths.contains(f))
}

fn changes(base: &Claim, head: &Claim, changed_paths: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    if base.says != head.says {
        out.push(format!("reworded from {:?}", base.says));
    }
    if base.test.as_ref().map(|t| (&t.run, &t.files))
        != head.test.as_ref().map(|t| (&t.run, &t.files))
    {
        out.push("its test command or test files list changed".to_string());
    }
    if base.test.as_ref().map(|t| (&t.fails_with, t.already_true))
        != head.test.as_ref().map(|t| (&t.fails_with, t.already_true))
    {
        out.push("its failure text changed".to_string());
    }
    if base.depends_on != head.depends_on {
        out.push("what it depends on changed".to_string());
    }
    if base.runtime != head.runtime {
        out.push("its runtime settings changed".to_string());
    }
    if base.review != head.review {
        out.push("what review may break on purpose changed".to_string());
    }
    if base.compare != head.compare {
        out.push("the differences it declares allowed changed".to_string());
    }
    let pin = |c: &Claim| c.proof.as_ref().map(|p| p.statement_sha256.clone());
    if pin(base) != pin(head) {
        out.push(
            "its pinned proof statement changed; only a person who read the new statement \
             may set the pin"
                .to_string(),
        );
    } else if base.proof != head.proof {
        out.push("its proof settings changed".to_string());
    }
    if base.required_strength != head.required_strength {
        out.push(format!(
            "its required strength changed from {}",
            base.required_strength.as_str()
        ));
    }
    let files = head
        .test
        .as_ref()
        .map(|t| t.files.as_slice())
        .unwrap_or_default();
    let edited: Vec<&str> = files
        .iter()
        .filter(|f| changed_paths.contains(f))
        .map(String::as_str)
        .collect();
    if !edited.is_empty() {
        out.push(format!("its test file was edited: {}", edited.join(", ")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXAMPLE: &str = r#"
version = 0

[[claim]]
id = "collection-names-link"
says = "Each collection name on an inbox row links to that collection."
depends_on = ["assets/js/inbox/Row.tsx", "assets/js/inbox/*.ts"]
required_strength = "shown"

[claim.test]
run = "node --test assets/js/inbox/test/row.test.tsx"
files = ["assets/js/inbox/test/row.test.tsx"]
fails_with = "AssertionError"

[[claim]]
id = "archive-keeps-collections"
says = "Archiving an entry keeps it in its collections."
needs = ["collection-names-link"]

[claim.test]
run = "mix test test/keepsake/archive_test.exs"
files = ["test/keepsake/archive_test.exs"]
already_true = true

[[claim]]
id = "refunds-bounded"
says = "A refund never exceeds its charge."
"#;

    #[test]
    fn parses_and_bounds_claims() {
        let c = parse(EXAMPLE.as_bytes()).unwrap();
        assert_eq!(c.len(), 3);
        let t0 = c[0].test.as_ref().unwrap();
        assert_eq!(t0.fails_with.as_deref(), Some("AssertionError"));
        assert_eq!(c[0].required_strength, Strength::Shown);
        assert!(c[0].narrowed());
        assert_eq!(c[2].depends_on, ["**"], "the default is the whole tree");
        assert!(!c[2].narrowed() && c[2].test.is_none());
        assert_eq!(c[1].required_strength, Strength::Checked);
        let no_marker = EXAMPLE.replace("fails_with = \"AssertionError\"\n", "");
        assert!(
            parse(no_marker.as_bytes()).is_err(),
            "fails_with is required"
        );
        let short = EXAMPLE.replace("\"AssertionError\"", "\"fail\"");
        assert!(
            parse(short.as_bytes()).is_err(),
            "a short marker matches anything"
        );
        for bad in [
            "../x.ts",
            ".vibecheck/x",
            ".git/x",
            "a//b",
            "/abs",
            "a/*.ts",
        ] {
            let text = EXAMPLE.replace(
                "files = [\"assets/js/inbox/test/row.test.tsx\"]",
                &format!("files = [\"{bad}\"]"),
            );
            assert!(parse(text.as_bytes()).is_err(), "files = {bad}");
        }
        let dangling = EXAMPLE.replace("needs = [\"collection-names-link\"]", "needs = [\"nope\"]");
        assert!(parse(dangling.as_bytes()).is_err());
        let dup = EXAMPLE.replace("archive-keeps-collections", "collection-names-link");
        assert!(parse(dup.as_bytes()).is_err());
        let typo = EXAMPLE.replace("says =", "sayz =");
        assert!(parse(typo.as_bytes()).is_err());
    }

    #[test]
    fn claim_hash_changes_with_any_part_of_the_definition() {
        let c = parse(EXAMPLE.as_bytes()).unwrap();
        let h = c[0].sha256().unwrap();
        let mut reworded = c[0].clone();
        reworded.says.push('!');
        assert_ne!(h, reworded.sha256().unwrap());
        let mut narrowed = c[0].clone();
        narrowed.depends_on.pop();
        assert_ne!(h, narrowed.sha256().unwrap());
        assert_eq!(h, parse(EXAMPLE.as_bytes()).unwrap()[0].sha256().unwrap());
    }

    #[test]
    fn depends_on_patterns_match_like_pathspecs() {
        assert!(path_matches(
            "assets/js/inbox/*.ts",
            "assets/js/inbox/router.ts"
        ));
        assert!(!path_matches(
            "assets/js/inbox/*.ts",
            "assets/js/inbox/test/x.ts"
        ));
        assert!(path_matches("assets/**/*.ts", "assets/x.ts"));
        assert!(path_matches("assets/**/*.ts", "assets/js/inbox/test/x.ts"));
        assert!(!path_matches("assets/**/*.ts", "lib/x.ts"));
        assert!(path_matches("lib/keepsake", "lib/keepsake/archive.ex"));
        assert!(!path_matches("lib/keepsake", "lib/keepsake_web/x.ex"));
        assert!(path_matches("lib/?.ex", "lib/a.ex") && !path_matches("lib/?.ex", "lib/ab.ex"));
    }

    #[test]
    fn deps_hash_follows_only_what_the_claim_depends_on() {
        let c = parse(EXAMPLE.as_bytes()).unwrap();
        let e = |p: &str, oid: &str| TreeEntry {
            mode: "100644".into(),
            oid: oid.into(),
            path: p.into(),
        };
        let tree = vec![
            e("assets/js/inbox/Row.tsx", "a1"),
            e("assets/js/inbox/test/row.test.tsx", "t1"),
            e("lib/other.ex", "o1"),
            e(".vibecheck/out/x", "v1"),
        ];
        let h = deps_sha256(&c[0], &tree);
        let mut other = tree.clone();
        other[2].oid = "o2".into();
        other[3].oid = "v2".into();
        assert_eq!(
            h,
            deps_sha256(&c[0], &other),
            "unrelated files and proofs don't count"
        );
        let mut row = tree.clone();
        row[0].oid = "a2".into();
        assert_ne!(h, deps_sha256(&c[0], &row));
        let mut test = tree.clone();
        test[1].oid = "t2".into();
        assert_ne!(h, deps_sha256(&c[0], &test), "the test file counts too");
        assert_ne!(
            deps_sha256(&c[2], &tree),
            deps_sha256(&c[2], &other),
            "the default is everything"
        );
        let parsed = parse_ls_tree(b"100644 blob a1\tsrc/a b.rs\0").unwrap();
        assert_eq!(parsed[0].path, "src/a b.rs");
    }

    #[test]
    fn optional_tables_parse_count_in_the_hash_and_are_flagged() {
        let plain = parse(EXAMPLE.as_bytes()).unwrap();
        let json = serde_json::to_string(&plain[0]).unwrap();
        for key in ["runtime", "review", "compare", "proof"] {
            assert!(
                !json.contains(key),
                "absent tables leave the hash alone: {json}"
            );
        }
        let tables = r#"
version = 0
[[claim]]
id = "a"
says = "A."
depends_on = ["core/**"]
[claim.test]
run = "true"
files = ["core/t.rs"]
fails_with = "AssertionError"
[claim.runtime]
probes = ["refunds"]
min_observations = 100
[claim.review]
mutate = ["core/src/*.rs"]
[claim.compare]
declared = ["error_text"]
[claim.proof]
crate = "core"
functions = ["core::refund"]
statement_sha256 = "68b73fe8a5c509c1c9178891310638244196003e04a30f389afa53c41253ae11"
"#;
        let a = parse(tables.as_bytes()).unwrap();
        assert_eq!(a[0].runtime.as_ref().unwrap().environment, "production");
        let repinned = tables.replace("68b7", "0000");
        let b = parse(repinned.as_bytes()).unwrap();
        assert_ne!(a[0].sha256().unwrap(), b[0].sha256().unwrap());
        let c = compare(&a, &b, &[]);
        assert!(
            c.kept[0].changes[0].contains("pinned proof statement"),
            "{:?}",
            c.kept[0].changes
        );
        let narrow = tables.replace(
            "depends_on = [\"core/**\"]",
            "depends_on = [\"core/src/a.rs\"]",
        );
        assert!(parse(narrow.as_bytes())
            .unwrap_err()
            .contains("whole crate"));
        let zero = tables.replace("min_observations = 100", "min_observations = 0");
        assert!(parse(zero.as_bytes()).is_err());
        let unknown = tables.replace("declared =", "excused =");
        assert!(parse(unknown.as_bytes()).is_err());
    }

    #[test]
    fn strength_ladder() {
        assert!(Strength::ShownBroadly.meets(Strength::Shown));
        assert!(!Strength::Checked.meets(Strength::Shown));
        assert!(!Strength::Proved.meets(Strength::Checked));
        assert!(!Strength::ShownBroadly.meets(Strength::Reviewed));
        assert!(Strength::Reviewed.meets(Strength::Reviewed));
    }

    #[test]
    fn compare_sorts_new_kept_removed_untested_and_flags_edits() {
        let all = parse(EXAMPLE.as_bytes()).unwrap();
        let c = compare(&[], &all, &[]);
        assert_eq!(c.new.len(), 1, "an already_true claim is not new");
        assert!(c.kept[0].added);
        assert_eq!(c.untested.len(), 1);
        assert_eq!(
            c.untested_changes.len(),
            1,
            "a new untested claim is flagged"
        );
        let mut reworded = all.clone();
        reworded[2].says = "Something else.".into();
        let c = compare(&all, &reworded, &[]);
        assert_eq!(
            c.untested_changes.len(),
            1,
            "a changed untested claim is flagged"
        );
        assert!(compare(&all, &all, &[]).untested_changes.is_empty());
        let mut head = all.clone();
        head[0].says = "Collection names link.".into();
        let c = compare(
            &all,
            &head[..1],
            &["assets/js/inbox/test/row.test.tsx".into()],
        );
        assert!(c.new.is_empty());
        assert_eq!(c.removed.len(), 2);
        assert_eq!(c.kept[0].changes.len(), 2, "{:?}", c.kept[0].changes);
        assert_eq!(c.kept[0].old_test.as_ref(), Some(&all[0]), "edited test");
        let c = compare(&all, &head[..1], &["assets/js/inbox/row.tsx".into()]);
        assert_eq!(c.kept[0].old_test, None, "only the code changed");
        let changed = [
            "assets/js/inbox/Row.tsx".into(),
            "assets/js/inbox/test/row.test.tsx".into(),
            "README.md".into(),
        ];
        let c = compare(&all, &head[..1], &changed);
        assert_eq!(
            c.kept[0].touched,
            ["assets/js/inbox/Row.tsx"],
            "not its test, not others"
        );
    }
}
