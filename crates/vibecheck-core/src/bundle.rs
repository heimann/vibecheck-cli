//! The attestation bundle (`attestation.json`) and its canonical bytes.
//!
//! Canonical JSON here means: object keys sorted bytewise, no insignificant
//! whitespace, integers only, and serde_json's string escaping. The file on
//! disk is exactly the canonical bytes of the whole bundle plus one newline;
//! the signature covers the canonical bytes of the bundle without `signature`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::limits::MAX_JSON_NODES;

/// Bundles with claims. Bundles written before claims existed carry
/// `SCHEMA_V0` and no `claims` field; validate still accepts them.
pub const SCHEMA: &str = "vibecheck/attestation/v1";
pub const SCHEMA_V0: &str = "vibecheck/attestation/v0";
pub const BUNDLE_FILE: &str = "attestation.json";
/// The bundle's name until it is published. validate never accepts it.
pub const PENDING_FILE: &str = ".attestation.json.pending";
/// A previous bundle's name once a re-run starts replacing it.
pub const REPLACED_FILE: &str = ".attestation.json.replaced";
pub const SIGNATURE_ALG: &str = "ed25519";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Attestation {
    pub schema: String,
    pub subject: Subject,
    pub change: Change,
    pub environment: Environment,
    pub agent: Agent,
    /// Setup commands, recorded like checks. Not in the spec's example.
    pub setup: Vec<StepRecord>,
    pub checks: Vec<StepRecord>,
    /// Checks that did not run because no changed path matched their
    /// `when_changed`. They count for nothing: a pass says only that the
    /// checks in `checks` passed. Left out when every check ran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<SkippedCheck>,
    /// What the change claims and how each claim's test did. Absent
    /// only in `SCHEMA_V0` bundles.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claims: Option<ClaimsRecord>,
    pub result: Verdict,
    pub started_at: String,
    pub finished_at: String,
    // A signed-in session's block (`session::Block`) sits beside these
    // fields in the file, not in this struct: see `file_bytes_with`.
    pub signature: Signature,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Subject {
    /// Remote URL of `origin` with any credentials removed; self-reported.
    pub repo: String,
    pub head_commit: String,
    pub tree_hash: String,
    pub base_commit: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    pub files_changed: u64,
    pub insertions: u64,
    pub deletions: u64,
    pub paths: Vec<String>,
    pub config_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Environment {
    /// The worktree's tracked files were unchanged after every step ran.
    pub clean_worktree: bool,
    /// The user's checkout had uncommitted changes (`--allow-dirty`).
    pub dirty: bool,
    pub platform: String,
    pub vibecheck_version: String,
    pub env_passed: Vec<String>,
    pub caches_shared: Vec<String>,
    pub config_sha256: String,
    /// The version of each common toolchain (`elixir`, `erlang`, `node`,
    /// `python3`, `go`, `rustc`) the checks were seen running: Erlang and
    /// Elixir read from the install the running VM names, the others asked of
    /// the exact executable that ran. A tool no check was seen running, seen
    /// in more than one version, or whose version could not be read, is not
    /// listed. Written as `tools_ran`; left out when empty, so older bundles
    /// read the same.
    #[serde(
        rename = "tools_ran",
        default,
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub tools: BTreeMap<String, String>,
    /// `tools`, as vibecheck wrote it from 47e550f2 until `tools_ran` came in.
    /// Up to 74f3282a it held what vibecheck's own PATH gave, which may not be
    /// what the checks ran (links' checks ran Elixir 1.20.4 through mise while
    /// it said 1.20.5), and a record cannot say which kind it is. So it is
    /// still read, keeping those bundles valid, but never written and never
    /// given out as versions.
    #[serde(rename = "tools", default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools_from_own_path: BTreeMap<String, String>,
    /// Global settings files outside the repo, such as `~/.gitconfig`, whose
    /// contents changed between the first step and the last. Left out when
    /// none did, so older bundles read the same.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub global_settings_changed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Agent {
    /// Self-reported by the agent; nothing checks it.
    pub session: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepRecord {
    pub id: String,
    pub kind: String,
    pub command: String,
    pub required: bool,
    /// `null` when the process did not exit by itself (killed by a signal).
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub timed_out: bool,
    pub log_limit_exceeded: bool,
    pub duration_ms: u64,
    pub log_path: String,
    pub log_sha256: String,
}

/// A check this run skipped, with the patterns no changed path matched,
/// so anyone holding the bundle can see the skip was by the rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkippedCheck {
    pub id: String,
    pub kind: String,
    pub command: String,
    pub required: bool,
    pub when_changed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClaimsRecord {
    /// A claims.toml exists at the base or the new code.
    pub set_up: bool,
    /// SHA-256 of `claims.toml` at the new code and at the base, if present.
    pub file_sha256: Option<String>,
    pub base_file_sha256: Option<String>,
    /// Why this change has nothing to show, as the agent wrote it (self-reported).
    pub reason: Option<String>,
    /// Setup run in the base copy; empty when no claim is new.
    pub base_setup: Vec<StepRecord>,
    /// The base copy's tracked files were unchanged after its steps ran, so
    /// every old-code run saw the old code. True when there was no base copy.
    pub base_unchanged: bool,
    pub new: Vec<NewRecord>,
    pub kept: Vec<KeptRecord>,
    pub removed: Vec<RemovedRecord>,
    /// Claims with no test that this change added or redefined. Nothing in
    /// the run checks them; they are recorded only to be flagged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub untested: Vec<UntestedRecord>,
    /// What a passing run shows; `None` exactly when the result is fail.
    pub evidence: Option<EvidenceKind>,
}

/// A claim this change adds: its test on the old code, then on the new.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRecord {
    pub id: String,
    pub says: String,
    /// The contract's `claim_sha256` and `deps_sha256` at the new code.
    pub claim_sha256: String,
    pub deps_sha256: String,
    pub files: Vec<String>,
    pub fails_with: String,
    pub before: StepRecord,
    /// The first line of the old-code log that contains `fails_with`.
    pub matched_line: Option<String>,
    pub after: StepRecord,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeptRecord {
    pub id: String,
    pub says: String,
    /// The contract's `claim_sha256` and `deps_sha256` at the new code.
    pub claim_sha256: String,
    pub deps_sha256: String,
    /// Added in this change for behavior the code already had.
    pub added: bool,
    /// What changed about it in this change, in plain words; flagged for a person.
    pub changes: Vec<String>,
    pub after: StepRecord,
    /// The base's version of its test, run on the new code; present when
    /// this change edited the test. It must pass too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_test: Option<StepRecord>,
    /// How many files this change touched that the claim depends on (its
    /// test files left out), and the first `MAX_TOUCHED_LISTED` of them.
    /// Its test passing says nothing about new code in them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub touched_count: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub touched: Vec<String>,
    /// When this change edited the claim's test: the new test run on the
    /// old code (the base when the change also touched the claim's code,
    /// else its `origin`). If it failed there the way an assertion fails,
    /// the change is shown for this claim too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rerun: Option<Rerun>,
}

/// A kept claim's edited test, run on the base copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rerun {
    pub fails_with: String,
    pub before: StepRecord,
    pub matched_line: Option<String>,
    /// Set when the change edited only the test, not the claim's code: the
    /// run's base then has the same code, so the new test ran instead on
    /// the base of the claim's last shown record, from before the behavior.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
}

/// A copy of the code from before a claim's behavior existed, as its last
/// shown evidence record names it, set up like the base copy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Origin {
    pub commit: String,
    pub setup: Vec<StepRecord>,
    /// Its tracked files were unchanged after its steps ran.
    pub unchanged: bool,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UntestedRecord {
    pub id: String,
    pub says: String,
    pub claim_sha256: String,
    /// What changed about it, in plain words; flagged for a person.
    pub changes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemovedRecord {
    pub id: String,
    pub says: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceKind {
    Shown,
    NotShown,
    NotSetUp,
}

impl EvidenceKind {
    /// The headline, in plain words.
    pub fn headline(self) -> &'static str {
        match self {
            EvidenceKind::Shown => "change shown, nothing else broke",
            EvidenceKind::NotShown => "nothing else broke, change not shown",
            EvidenceKind::NotSetUp => {
                "nothing else broke; no claims.toml, so the change is not shown"
            }
        }
    }
}

impl ClaimsRecord {
    /// Every step this record holds, in the order they ran.
    pub fn steps(&self) -> impl Iterator<Item = &StepRecord> {
        self.base_setup
            .iter()
            .chain(self.new.iter().map(|n| &n.before))
            .chain(self.new.iter().map(|n| &n.after))
            .chain(self.kept.iter().map(|k| &k.after))
            .chain(self.kept.iter().filter_map(|k| k.old_test.as_ref()))
            .chain(
                self.kept
                    .iter()
                    .filter_map(|k| k.rerun.as_ref())
                    .flat_map(|r| {
                        std::iter::once(&r.before)
                            .chain(r.origin.iter().flat_map(|o| o.setup.iter()))
                    }),
            )
    }

    /// Flags for a person: removed claims and kept ones that changed.
    pub fn flags(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .removed
            .iter()
            .map(|r| format!("claim {} was removed: {:?}", r.id, r.says))
            .collect();
        for k in &self.kept {
            for c in &k.changes {
                out.push(format!("claim {}: {c}", k.id));
            }
        }
        for u in &self.untested {
            for c in &u.changes {
                out.push(format!("claim {} (no test): {c}", u.id));
            }
        }
        out
    }
}

/// A step succeeded: it exited 0 by itself, in time, within its log bound.
pub fn succeeded(s: &StepRecord) -> bool {
    s.exit_code == Some(0) && s.signal.is_none() && !s.timed_out && !s.log_limit_exceeded
}

/// The state name, everywhere it is exported, for a kept claim whose test
/// passes but whose dependencies this change touched. It is never proof
/// about the change: readers must not count it as holding for it.
pub const OLD_CASES_ONLY: &str = "old_cases_only";

impl KeptRecord {
    /// Its test passes, but the change touched code it depends on, so the
    /// pass covers only the cases the test already had, unless its edited
    /// test failed on the old code: then the change is shown for it.
    pub fn old_cases_only(&self, p: &ClaimsRecord) -> bool {
        holds(self) && self.touched_count > 0 && !self.shown_again(p)
    }

    /// Its edited test failed on the old code the way an assertion fails,
    /// and both its tests pass now.
    pub fn shown_again(&self, p: &ClaimsRecord) -> bool {
        holds(self) && self.edited_failed_on_old_code(p)
    }

    /// Its edited test failed on the old code the way an assertion fails,
    /// whether or not the claim holds now.
    pub fn edited_failed_on_old_code(&self, p: &ClaimsRecord) -> bool {
        self.rerun.as_ref().is_some_and(|r| {
            let (unchanged, setup) = match &r.origin {
                Some(o) => (o.unchanged, o.setup.as_slice()),
                None => (p.base_unchanged, p.base_setup.as_slice()),
            };
            failed_on_old_code(
                unchanged,
                setup,
                &r.before,
                &r.fails_with,
                r.matched_line.as_deref(),
            )
        })
    }
}

impl ClaimsRecord {
    /// Ids of kept claims that hold only for their old cases.
    pub fn old_cases_only(&self) -> Vec<&str> {
        self.kept
            .iter()
            .filter(|k| k.old_cases_only(self))
            .map(|k| k.id.as_str())
            .collect()
    }
}

/// A kept claim holds: its test passes on the new code, and so does the
/// base's version of it when the change edited the test.
pub fn holds(k: &KeptRecord) -> bool {
    succeeded(&k.after) && k.old_test.as_ref().is_none_or(succeeded)
}

/// The old code failed this claim's test the way an assertion fails: the
/// base copy was set up, and the test exited non-zero by itself, in time,
/// with the failure text in its log.
pub fn failed_before(p: &ClaimsRecord, n: &NewRecord) -> bool {
    failed_on_base(p, &n.before, &n.fails_with, n.matched_line.as_deref())
}

pub fn failed_on_base(
    p: &ClaimsRecord,
    b: &StepRecord,
    fails_with: &str,
    matched_line: Option<&str>,
) -> bool {
    failed_on_old_code(p.base_unchanged, &p.base_setup, b, fails_with, matched_line)
}

/// The same rule for any copy of old code: it was set up and left
/// unchanged, and the test failed by itself, in time, at its failure text.
pub fn failed_on_old_code(
    unchanged: bool,
    setup: &[StepRecord],
    b: &StepRecord,
    fails_with: &str,
    matched_line: Option<&str>,
) -> bool {
    unchanged
        && setup.iter().all(succeeded)
        && matches!(b.exit_code, Some(code) if code != 0)
        && b.signal.is_none()
        && !b.timed_out
        && !b.log_limit_exceeded
        && !fails_with.is_empty()
        && matched_line.is_some_and(|l| l.contains(fails_with))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Fail,
}

impl Verdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Fail => "fail",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Signature {
    pub alg: String,
    pub key_id: String,
    /// Base64 of the 32-byte ed25519 public key that made `sig`.
    pub public_key: String,
    pub sig: String,
}

impl StepRecord {
    pub fn outcome(&self) -> vibecheck_result::StepOutcome {
        vibecheck_result::StepOutcome {
            required: self.required,
            exit_code: self.exit_code,
            timed_out: self.timed_out,
            log_limit_exceeded: self.log_limit_exceeded,
        }
    }
}

/// The proved decisions (crates/vibecheck-result) applied to every recorded
/// step: whether the checks pass, then, with claims, what the run shows.
/// Returns the result and the evidence a pass carries.
pub fn compute_verdict(
    setup: &[StepRecord],
    checks: &[StepRecord],
    worktree_unchanged: bool,
    claims_run: Option<&ClaimsRecord>,
) -> (Verdict, Option<EvidenceKind>) {
    let outcomes: Vec<_> = setup
        .iter()
        .chain(checks.iter())
        .map(StepRecord::outcome)
        .collect();
    let checks_pass = vibecheck_result::compute_pass(&outcomes, worktree_unchanged);
    let Some(p) = claims_run else {
        let verdict = if checks_pass {
            Verdict::Pass
        } else {
            Verdict::Fail
        };
        return (verdict, None);
    };
    let new: Vec<_> = p
        .new
        .iter()
        .map(|n| vibecheck_result::NewClaim {
            failed_before: failed_before(p, n),
            passed_after: succeeded(&n.after),
        })
        // A kept claim whose edited test failed on the old code is shown
        // for this change too. One that showed nothing is left out, so an
        // edited test that does not fail on the old code never fails a run.
        .chain(
            p.kept
                .iter()
                .filter(|k| k.shown_again(p))
                .map(|k| vibecheck_result::NewClaim {
                    failed_before: true,
                    passed_after: holds(k),
                }),
        )
        .collect();
    let kept: Vec<bool> = p.kept.iter().map(holds).collect();
    let outcome =
        vibecheck_result::compute_outcome(checks_pass, p.set_up, &new, &kept, p.reason.is_some());
    let evidence = outcome.map(|e| match e {
        vibecheck_result::Evidence::Shown => EvidenceKind::Shown,
        vibecheck_result::Evidence::NotShown => EvidenceKind::NotShown,
        vibecheck_result::Evidence::NotSetUp => EvidenceKind::NotSetUp,
    });
    let verdict = if evidence.is_some() {
        Verdict::Pass
    } else {
        Verdict::Fail
    };
    // A pass needs passing checks, whatever the claims say.
    assert!(verdict == Verdict::Fail || checks_pass);
    (verdict, evidence)
}

impl Attestation {
    /// Every recorded step, for checking logs.
    pub fn all_steps(&self) -> Vec<&StepRecord> {
        let mut steps: Vec<&StepRecord> = self.setup.iter().chain(&self.checks).collect();
        if let Some(p) = &self.claims {
            steps.extend(p.steps());
        }
        steps
    }
}

/// Canonical bytes of a JSON value. Fails on floats, which have no single form.
pub fn canonical_bytes(value: &Value) -> Result<Vec<u8>, String> {
    check_integers_only(value)?;
    serde_json::to_vec(value).map_err(|e| format!("cannot serialize JSON: {e}"))
}

/// The bytes the signature covers: the bundle with its `signature` field removed.
pub fn signing_bytes(bundle: &Value) -> Result<Vec<u8>, String> {
    let mut unsigned = bundle.clone();
    let object = unsigned
        .as_object_mut()
        .ok_or("bundle is not a JSON object")?;
    if object.remove("signature").is_none() {
        return Err("bundle has no signature field".into());
    }
    canonical_bytes(&unsigned)
}

/// The exact bytes of `attestation.json`.
pub fn file_bytes(bundle: &Attestation) -> Result<Vec<u8>, String> {
    file_bytes_with(bundle, None)
}

/// The exact bytes of `attestation.json` with an optional top-level
/// `session` block (`session::Block`), which the signature covers.
pub fn file_bytes_with(bundle: &Attestation, session: Option<&Value>) -> Result<Vec<u8>, String> {
    let mut value =
        serde_json::to_value(bundle).map_err(|e| format!("cannot serialize bundle: {e}"))?;
    if let (Some(s), Some(o)) = (session, value.as_object_mut()) {
        o.insert("session".into(), s.clone());
    }
    let mut bytes = canonical_bytes(&value)?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Walks the value with an explicit, bounded stack (no recursion).
fn check_integers_only(root: &Value) -> Result<(), String> {
    let mut stack: Vec<&Value> = vec![root];
    let mut visited: usize = 0;
    while let Some(v) = stack.pop() {
        visited += 1;
        if visited > MAX_JSON_NODES {
            return Err(format!("JSON has more than {MAX_JSON_NODES} values"));
        }
        match v {
            Value::Number(n) if !(n.is_i64() || n.is_u64()) => {
                return Err("JSON contains a non-integer number".into());
            }
            Value::Array(items) => stack.extend(items.iter()),
            Value::Object(map) => stack.extend(map.values()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn canonical_form_sorts_keys_and_drops_whitespace() {
        let v = json!({"b": 1, "a": {"d": [true, null], "c": "x"}});
        assert_eq!(
            canonical_bytes(&v).unwrap(),
            br#"{"a":{"c":"x","d":[true,null]},"b":1}"#
        );
        assert!(canonical_bytes(&json!({"a": 1.5})).is_err());
    }

    #[test]
    fn signing_bytes_exclude_only_the_signature() {
        let v = json!({"z": 1, "signature": {"sig": "x"}, "a": 2});
        assert_eq!(signing_bytes(&v).unwrap(), br#"{"a":2,"z":1}"#);
        assert!(signing_bytes(&json!({"a": 1})).is_err());
    }
}
