//! The gate's flows. `check` is the write-time view (nothing changes),
//! `ship` the deploy step, `observe` the runtime side, and `set_policy`,
//! `approve` and `submit` the only ways anything enters the gate's state.
//! The caller holds the store's lock around every flow that writes.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;
use vibecheck_core::keys::TrustedKey;
use vibecheck_gate_decide::{may_ship, Checks};

use crate::claims::Defined as Claim;
use crate::evidence::{check as check_record, RawRecord, RECORD_FILE, RETIRED_DIR};
use crate::graph::{evaluate_old_cases, ClaimView};
use crate::limits::{MAX_APPROVALS, MAX_APPROVAL_BYTES, MAX_POLICY_BYTES, MAX_REASONS};
use crate::load::EVIDENCE_DIR;
use crate::load::{self, Found, Retired, Snapshot};
use crate::policy::{self, Hold, OnViolation, Policy};
use crate::state::{self, Flag, Live, State, APPROVALS, POLICY, POLICY_SIG};
use crate::traits::{Entry, Fallible, Repo, Store};
use vibecheck_core::receipt::RECEIPT_FILE;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CantTell {
    pub origin: String,
    pub why: String,
}

/// Everything the gate decided about one commit, and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub commit: String,
    pub tree: String,
    pub live: Option<String>,
    pub may_ship: bool,
    pub policy_serial: Option<u64>,
    /// The gate's other checks that failed, in plain words.
    pub problems: Vec<String>,
    /// Claims this change touches: new, or their code differs from what is live.
    pub touched: Vec<String>,
    pub claims: Vec<ClaimView>,
    /// Claims what is live has and this commit does not.
    pub retired: Vec<String>,
    pub cant_tell: Vec<CantTell>,
    /// Records that cannot be checked but say they were made for other
    /// code or another wording of their claim; they do not block.
    pub out_of_date: Vec<CantTell>,
    /// Records this change retires, each flagged for a person.
    pub retired_records: Vec<String>,
}

/// How much of the gate applies. A rollback target already passed the
/// checks about how it was changed when it shipped; only its claims and
/// run bundle are asked about again, with the evidence known now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Change,
    Rollback,
}

pub struct Gate<'a> {
    pub repo: &'a dyn Repo,
    pub store: &'a dyn Store,
    pub cache: &'a load::Cache,
}

/// The policy, if it is the owner's and not older than one already accepted.
fn policy_now(store: &dyn Store, owner: &TrustedKey, seen: u64) -> Result<Policy, String> {
    let bytes = store
        .read(POLICY, MAX_POLICY_BYTES)?
        .ok_or("the gate has no policy yet")?;
    let sig = store
        .read(POLICY_SIG, 4096)?
        .ok_or("the policy has no signature")?;
    let sig = String::from_utf8(sig).map_err(|_| "policy signature is not UTF-8".to_string())?;
    let p = policy::check_signed(&bytes, &sig, owner)?;
    if p.serial < seen {
        return Err(format!(
            "the policy is serial {}, older than serial {seen} already accepted",
            p.serial
        ));
    }
    Ok(p)
}

/// Used only to show claims when the real policy cannot be read; nothing
/// it allows can ship, because `policy_authentic` is then false.
fn strictest() -> Fallible<Policy> {
    policy::parse(b"version = 0\nserial = 0\ntrust = \"re-run\"\n")
}

fn approvals(store: &dyn Store, owner: &TrustedKey) -> Fallible<BTreeSet<String>> {
    let mut items = BTreeSet::new();
    let names = store.list(APPROVALS)?;
    if names.len() > MAX_APPROVALS {
        return Err(format!("more than {MAX_APPROVALS} approvals"));
    }
    for name in names {
        let Some(bytes) = store.read(&format!("{APPROVALS}/{name}"), MAX_APPROVAL_BYTES)? else {
            continue;
        };
        // Stored approvals were checked on the way in; a bad one now means
        // the store was edited, and it counts for nothing.
        if let Ok(a) = policy::check_approval(&bytes, owner) {
            items.extend(a.items);
        }
    }
    Ok(items)
}

fn changed_paths(base: Option<&Snapshot>, head: &Snapshot) -> Vec<String> {
    let index = |s: &Snapshot| -> BTreeMap<String, Entry> {
        s.code().into_iter().map(|e| (e.path.clone(), e)).collect()
    };
    let new = index(head);
    let old = base.map(index).unwrap_or_default();
    let mut paths: BTreeSet<String> = BTreeSet::new();
    for (p, e) in &new {
        if old.get(p) != Some(e) {
            paths.insert(p.clone());
        }
    }
    paths.extend(old.keys().filter(|p| !new.contains_key(*p)).cloned());
    paths.into_iter().collect()
}

struct Facts<'a> {
    policy: &'a Policy,
    head: &'a Snapshot,
    base: Option<&'a Snapshot>,
    claims: &'a [Claim],
    base_claims: &'a [Claim],
    approved: &'a BTreeSet<String>,
    /// A valid passing run bundle for this tree, with the claims it says
    /// hold only for their old cases; or why there is none.
    bundle: &'a Result<Vec<String>, String>,
    /// Evidence records that failed their own checks, and why.
    cant_tell: &'a [(String, String)],
    /// Records retired at this commit.
    retired: &'a [Retired],
}

fn protected_ok(f: &Facts, changed: &[String], problems: &mut Vec<String>) -> bool {
    let mut ok = true;
    for path in changed
        .iter()
        .filter(|p| f.policy.protected.iter().any(|g| g.matches(p)))
    {
        let oid = f.head.get(path).map_or("deleted", |e| e.oid.as_str());
        if !f.approved.contains(&format!("file {path} {oid}")) {
            problems.push(format!(
                "{path} is protected and this version of it has no owner approval"
            ));
            ok = false;
        }
    }
    ok
}

fn coverage_ok(f: &Facts, changed: &[String], problems: &mut Vec<String>) -> bool {
    let mut ok = true;
    for path in changed
        .iter()
        .filter(|p| f.policy.coverage.iter().any(|g| g.matches(p)))
    {
        if f.head.get(path).is_some() && !f.claims.iter().any(|c| c.covers(path)) {
            problems.push(format!("{path} changed and no claim depends on it"));
            ok = false;
        }
    }
    ok
}

fn claim_changes_ok(f: &Facts, problems: &mut Vec<String>) -> bool {
    let held = |h: Hold| f.policy.hold.contains(&h);
    let mut ok = true;
    for c in f.claims {
        let before = f.base_claims.iter().find(|b| b.id() == c.id());
        let kind = match before {
            None => Hold::Added,
            Some(b) if b.claim_sha256 != c.claim_sha256 => Hold::Changed,
            Some(_) => continue,
        };
        if held(kind)
            && !f
                .approved
                .contains(&format!("claim {} {}", c.id(), c.claim_sha256))
        {
            let what = if kind == Hold::Added {
                "is new"
            } else {
                "was redefined"
            };
            problems.push(format!(
                "claim {} {what} and the owner has not approved it",
                c.id()
            ));
            ok = false;
        }
    }
    for b in f
        .base_claims
        .iter()
        .filter(|b| !f.claims.iter().any(|c| c.id() == b.id()))
    {
        if held(Hold::Retired) && !f.approved.contains(&format!("retire {}", b.id())) {
            problems.push(format!(
                "claim {} was removed and the owner has not approved it",
                b.id()
            ));
            ok = false;
        }
    }
    ok
}

/// Evidence that was committed in what is live must still be there, so a
/// change cannot ship by deleting a record that says something is broken.
/// The one way out is `vibecheck evidence retire`: the same files under
/// `.vibecheck/retired/`, with a reason. Retired records stay too.
fn evidence_kept(f: &Facts, problems: &mut Vec<String>) -> bool {
    let Some(base) = f.base else { return true };
    let live = format!("{EVIDENCE_DIR}/");
    let retired = format!("{RETIRED_DIR}/");
    let mut ok = true;
    for e in base
        .files
        .iter()
        .filter(|e| e.path.starts_with(&live) || e.path.starts_with(&retired))
    {
        if f.head.get(&e.path) == Some(e) || retired_with_reason(f, &e.path, e) {
            continue;
        }
        problems.push(format!(
            "evidence {} that is live was removed or edited",
            e.path
        ));
        ok = false;
    }
    ok
}

/// Whether `path`, a live record's file, sits unchanged in the retired
/// folder at this commit, in a record directory that has a reason.
fn retired_with_reason(f: &Facts, path: &str, e: &Entry) -> bool {
    let Some(rest) = path.strip_prefix(EVIDENCE_DIR) else {
        return false;
    };
    let moved = format!("{RETIRED_DIR}{rest}");
    let same = f
        .head
        .get(&moved)
        .is_some_and(|m| m.oid == e.oid && m.mode == e.mode);
    same && f.retired.iter().any(|r| {
        r.reason.as_deref().is_some_and(|w| !w.is_empty())
            && rest.starts_with(&format!("{}/", &r.was[EVIDENCE_DIR.len()..]))
    })
}

/// Records this change retires: live at the base, retired here.
fn newly_retired<'a>(f: &'a Facts) -> Vec<&'a Retired> {
    let Some(base) = f.base else {
        return Vec::new();
    };
    f.retired
        .iter()
        .filter(|r| base.get(&format!("{}/{RECORD_FILE}", r.was)).is_some())
        .collect()
}

/// A person approves each retirement, as for a removed claim, when the
/// policy holds removals.
fn retirements_ok(f: &Facts, problems: &mut Vec<String>) -> bool {
    if !f.policy.hold.contains(&Hold::Retired) {
        return true;
    }
    let mut ok = true;
    for r in newly_retired(f) {
        let id = r.was[EVIDENCE_DIR.len() + 1..].replacen('/', " ", 1);
        if !f.approved.contains(&format!("retire-record {id}")) {
            problems.push(format!("{}, and the owner has not approved it", r.line()));
            ok = false;
        }
    }
    ok
}

/// A record that fails its own checks counts for nothing, so it might be
/// one that says broken with its signature or bytes damaged; the change
/// waits until it is fixed or removed.
fn evidence_readable(f: &Facts, problems: &mut Vec<String>) -> bool {
    for (origin, why) in f.cant_tell {
        problems.push(format!(
            "evidence {origin} cannot be checked ({why}); it might be one that says broken"
        ));
    }
    f.cant_tell.is_empty()
}

fn touched(f: &Facts) -> Vec<String> {
    let base_code = f.base.map(Snapshot::code).unwrap_or_default();
    let head_code = f.head.code();
    f.claims
        .iter()
        .filter(|c| match f.base_claims.iter().find(|b| b.id() == c.id()) {
            None => true,
            Some(b) => {
                b.claim_sha256 != c.claim_sha256
                    || b.deps_sha256(&base_code) != c.deps_sha256(&head_code)
            }
        })
        .map(|c| c.id().to_string())
        .collect()
}

impl Gate<'_> {
    /// The whole decision for `commit` against what is live now.
    fn decide(&self, st: &State, commit: &str, mode: Mode) -> Fallible<Report> {
        let mut problems = Vec::new();
        let owner = state::owner(self.store)?;
        let (policy, policy_authentic) = match policy_now(self.store, &owner, st.seen_serial) {
            Ok(p) => (p, true),
            Err(e) => {
                problems.push(e);
                (strictest()?, false)
            }
        };
        let head = load::snapshot(self.repo, commit)?;
        let base = match &st.live {
            Some(l) if mode == Mode::Change => Some(load::snapshot(self.repo, &l.commit)?),
            _ => None,
        };
        let claims = match load::claims_at(self.repo, &head) {
            Ok(Some(c)) => Some(c),
            Ok(None) => {
                problems.push(format!("this commit has no {}", crate::claims::CLAIMS_FILE));
                None
            }
            Err(e) => {
                problems.push(e);
                None
            }
        };
        let base_claims = match &base {
            Some(b) => load::claims_at(self.repo, b)
                .ok()
                .flatten()
                .unwrap_or_default(),
            None => Vec::new(),
        };
        let claims_readable = claims.is_some();
        let claims = claims.unwrap_or_default();
        let found = self.found(&head, &policy, &claims)?;
        let approved = approvals(self.store, &owner)?;
        // Read even when the policy does not require a bundle: a bundle that
        // says a claim held only for its old cases must never be ignored.
        let bundle = load::bundle_ok(self.repo, &head, &policy);
        let cant_tell = found.cant_tell.clone();
        let retired = found.retired.clone();
        let facts = Facts {
            policy: &policy,
            head: &head,
            base: base.as_ref(),
            claims: &claims,
            base_claims: &base_claims,
            approved: &approved,
            bundle: &bundle,
            cant_tell: &cant_tell,
            retired: &retired,
        };
        let old_cases = load::old_cases(self.repo, &head, &policy);
        let (states, views) = evaluate_old_cases(
            &policy,
            &claims,
            &head.code(),
            &head.tree,
            &found.valid,
            &old_cases,
        );
        let checks = self.checks(
            &facts,
            st,
            mode,
            policy_authentic,
            claims_readable,
            &mut problems,
        )?;
        let ok = may_ship(&states, checks);
        Ok(self.report(&facts, st, ok, policy_authentic, problems, views, found))
    }

    /// Records in the tree and the gate's store; unreadable ones made for
    /// other code set aside as out of date.
    fn found(&self, head: &Snapshot, policy: &Policy, claims: &[Claim]) -> Fallible<Found> {
        let mut found = Found::default();
        load::repo_records(self.repo, head, policy, self.cache, &mut found)?;
        load::store_records(self.store, policy, self.cache, &mut found)?;
        found.set_aside_out_of_date(claims, &head.code());
        Ok(found)
    }

    fn checks(
        &self,
        f: &Facts,
        st: &State,
        mode: Mode,
        policy_authentic: bool,
        claims_readable: bool,
        problems: &mut Vec<String>,
    ) -> Fallible<Checks> {
        let bundle_ok = !f.policy.require_bundle
            || match f.bundle {
                Ok(_) => true,
                Err(e) => {
                    problems.push(e.clone());
                    false
                }
            };
        if claims_readable && f.claims.is_empty() {
            problems.push("claims.toml lists no claims, so nothing is proven".into());
        }
        if mode == Mode::Rollback {
            return Ok(Checks {
                policy_authentic,
                claims_readable,
                bundle_ok,
                protected_ok: true,
                coverage_ok: true,
                claim_changes_ok: true,
                evidence_kept: true,
                builds_on_live: true,
                // Rolling back away from code production saw break must
                // stay possible.
                evidence_readable: true,
            });
        }
        let changed = changed_paths(f.base, f.head);
        let builds_on_live = match &st.live {
            None => true,
            Some(l) => self.repo.is_ancestor(&l.commit, &f.head.commit)?,
        };
        if !builds_on_live {
            problems.push(
                "it does not build on what is live, so shipping it would remove work that \
                 shipped since; rebase onto what is live"
                    .into(),
            );
        }
        Ok(Checks {
            policy_authentic,
            claims_readable,
            bundle_ok,
            protected_ok: protected_ok(f, &changed, problems),
            coverage_ok: coverage_ok(f, &changed, problems),
            claim_changes_ok: claim_changes_ok(f, problems) & retirements_ok(f, problems),
            evidence_kept: evidence_kept(f, problems),
            builds_on_live,
            evidence_readable: evidence_readable(f, problems),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn report(
        &self,
        f: &Facts,
        st: &State,
        ok: bool,
        policy_authentic: bool,
        mut problems: Vec<String>,
        claims: Vec<ClaimView>,
        found: Found,
    ) -> Report {
        problems.truncate(MAX_REASONS);
        Report {
            commit: f.head.commit.clone(),
            tree: f.head.tree.clone(),
            live: st.live.as_ref().map(|l| l.commit.clone()),
            may_ship: ok,
            policy_serial: policy_authentic.then_some(f.policy.serial),
            problems,
            touched: touched(f),
            claims,
            retired: f
                .base_claims
                .iter()
                .filter(|b| !f.claims.iter().any(|c| c.id() == b.id()))
                .map(|b| b.id().to_string())
                .collect(),
            cant_tell: found
                .cant_tell
                .into_iter()
                .map(|(origin, why)| CantTell { origin, why })
                .collect(),
            out_of_date: found
                .out_of_date
                .into_iter()
                .map(|(origin, why)| CantTell { origin, why })
                .collect(),
            retired_records: newly_retired(f).into_iter().map(Retired::line).collect(),
        }
    }

    fn resolve(&self, rev: &str) -> Fallible<String> {
        self.repo
            .resolve(rev)?
            .ok_or_else(|| format!("{rev:?} does not name a commit"))
    }

    /// Write time: what the gate would say about `rev` now. Changes nothing.
    pub fn check(&self, rev: &str) -> Fallible<Report> {
        let st = state::load(self.store)?;
        self.decide(&st, &self.resolve(rev)?, Mode::Change)
    }

    /// Deploy time: ship `rev` if the gate allows it. `deploy` runs only
    /// then, and `rev` becomes live only if `deploy` succeeds.
    pub fn ship(
        &self,
        rev: &str,
        now: &str,
        deploy: &mut dyn FnMut(&str) -> Fallible<()>,
    ) -> Fallible<Report> {
        let mut st = state::load(self.store)?;
        let commit = self.resolve(rev)?;
        let mut report = self.decide(&st, &commit, Mode::Change)?;
        st.seq += 1;
        if report.may_ship {
            if let Err(e) = deploy(&commit) {
                report.may_ship = false;
                report.problems.push(format!("the deploy step failed: {e}"));
            }
        }
        if report.may_ship {
            st.seen_serial = st.seen_serial.max(report.policy_serial.unwrap_or(0));
            let live = Live {
                commit: commit.clone(),
                tree: report.tree.clone(),
                since: now.to_string(),
                seq: st.seq,
            };
            state::go_live(&mut st, live);
        }
        state::save(self.store, &st)?;
        state::log(
            self.store,
            st.seq,
            now,
            "ship",
            &commit,
            report.may_ship,
            &report.problems,
        )?;
        Ok(report)
    }

    /// Takes evidence from outside the repo, such as production's runtime
    /// records or a ledger's countersigned copies. It must check out by
    /// itself; whether it matches any claim is decided when it is used.
    pub fn submit(&self, raw: RawRecord) -> Fallible<String> {
        let st = state::load(self.store)?;
        let owner = state::owner(self.store)?;
        let keys = policy_now(self.store, &owner, st.seen_serial)
            .map(|p| p.ledger_keys)
            .unwrap_or_default();
        let v = check_record(&raw, &keys).map_err(|e| format!("evidence refused: {e}"))?;
        let dir = load::store_dir(&v.claim_id, &v.record_sha256);
        let paths = load::log_paths(&raw.bytes)?;
        for (i, path) in paths.iter().enumerate() {
            let bytes = raw.logs.get(path).ok_or("a log is missing")?;
            self.store.write_atomic(&format!("{dir}/log-{i}"), bytes)?;
        }
        if let Some(receipt) = &raw.receipt {
            self.store
                .write_atomic(&format!("{dir}/{RECEIPT_FILE}"), receipt)?;
        }
        // The record last: a record without its logs is never read.
        self.store
            .write_atomic(&format!("{dir}/{RECORD_FILE}"), &raw.bytes)?;
        Ok(v.record_sha256)
    }

    /// Runtime: re-asks the gate about what is live, with everything known
    /// now. If a claim of what is live no longer holds because evidence says
    /// it is broken, the policy decides: roll back to the newest earlier
    /// version that still passes, or flag it. `rollback` runs before the
    /// state changes; if it fails, nothing changes.
    pub fn recheck(
        &self,
        now: &str,
        rollback: &mut dyn FnMut(&str) -> Fallible<()>,
    ) -> Fallible<Option<Flag>> {
        let mut st = state::load(self.store)?;
        let Some(live) = st.live.clone() else {
            return Ok(None);
        };
        let report = self.decide(&st, &live.commit, Mode::Rollback)?;
        let broken: Vec<String> = report
            .claims
            .iter()
            .filter(|c| c.state == "broken")
            .map(|c| c.id.clone())
            .collect();
        if broken.is_empty()
            || st
                .flags
                .iter()
                .any(|f| f.commit == live.commit && f.claims == broken)
        {
            return Ok(None);
        }
        let owner = state::owner(self.store)?;
        let policy = policy_now(self.store, &owner, st.seen_serial)?;
        let target = match policy.on_violation {
            OnViolation::Flag => None,
            OnViolation::Rollback => self.safe_target(&st)?,
        };
        let action = match &target {
            Some(t) => {
                rollback(&t.commit)?;
                format!("rolled back to {}", t.commit)
            }
            None if policy.on_violation == OnViolation::Flag => "flagged".to_string(),
            None => "no safe version to roll back to; flagged".to_string(),
        };
        st.seq += 1;
        if let Some(t) = target {
            let at = st
                .history
                .iter()
                .rposition(|h| h.commit == t.commit)
                .unwrap_or(0);
            st.history.truncate(at);
            st.live = Some(Live {
                since: now.to_string(),
                seq: st.seq,
                ..t
            });
        }
        let flag = Flag {
            at: now.to_string(),
            commit: live.commit.clone(),
            claims: broken,
            action,
        };
        st.flags.push(flag.clone());
        state::save(self.store, &st)?;
        state::log(
            self.store,
            st.seq,
            now,
            "runtime",
            &live.commit,
            false,
            std::slice::from_ref(&flag.action),
        )?;
        Ok(Some(flag))
    }

    /// The newest earlier live version whose claims all hold now.
    fn safe_target(&self, st: &State) -> Fallible<Option<Live>> {
        for h in st.history.iter().rev() {
            if self.decide(st, &h.commit, Mode::Rollback)?.may_ship {
                return Ok(Some(h.clone()));
            }
        }
        Ok(None)
    }

    /// Submits a runtime record and rechecks what is live.
    pub fn observe(
        &self,
        raw: RawRecord,
        now: &str,
        rollback: &mut dyn FnMut(&str) -> Fallible<()>,
    ) -> Fallible<(String, Option<Flag>)> {
        let sha = self.submit(raw)?;
        Ok((sha, self.recheck(now, rollback)?))
    }

    /// Installs a policy, only if the owner signed it and its serial is
    /// higher than any accepted before (or the same policy again).
    pub fn set_policy(&self, bytes: &[u8], sig: &str, now: &str) -> Fallible<u64> {
        let mut st = state::load(self.store)?;
        let owner = state::owner(self.store)?;
        let p = policy::check_signed(bytes, sig, &owner)?;
        let current = policy_now(self.store, &owner, st.seen_serial).ok();
        let same = current.as_ref().is_some_and(|c| c.sha256 == p.sha256);
        if !same && (p.serial <= st.seen_serial || current.is_some_and(|c| p.serial <= c.serial)) {
            return Err(format!(
                "policy serial {} is not higher than the one in force",
                p.serial
            ));
        }
        self.store.write_atomic(POLICY_SIG, sig.trim().as_bytes())?;
        self.store.write_atomic(POLICY, bytes)?;
        st.seen_serial = p.serial;
        st.seq += 1;
        state::save(self.store, &st)?;
        state::log(self.store, st.seq, now, "policy", &p.sha256, true, &[])?;
        Ok(p.serial)
    }

    /// Stores an owner approval.
    pub fn approve(&self, bytes: &[u8], now: &str) -> Fallible<Vec<String>> {
        let owner = state::owner(self.store)?;
        let a = policy::check_approval(bytes, &owner)?;
        let name = format!("{}.json", vibecheck_core::digest::sha256_hex(bytes));
        self.store
            .write_atomic(&format!("{APPROVALS}/{name}"), bytes)?;
        let mut st = state::load(self.store)?;
        st.seq += 1;
        state::save(self.store, &st)?;
        state::log(self.store, st.seq, now, "approve", &name, true, &a.items)?;
        Ok(a.items)
    }
}
