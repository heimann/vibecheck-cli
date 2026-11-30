//! Many agents shipping to one repo through one gate, from a single seed.
//!
//! The code is five modules. A module's file may carry a `BUG` line, which
//! its test catches, or a `LATENT` line, which no test catches and only
//! production sees. That is the ground truth the invariants judge by; the
//! gate never sees it, only evidence.

use std::collections::BTreeMap;

use ed25519_dalek::SigningKey;
use serde_json::json;
use vibecheck_core::digest::sha256_hex;

use super::mem::{Files, MemRepo, MemStore};
use crate::claims::{self, Defined as Claim};
use crate::gate::{Gate, Report};
use crate::load;
use crate::state::{self, OWNER_KEY};
use crate::testkit::{self, At, Draft};
use crate::traits::{Repo, Store};

pub const MODULES: [&str; 5] = ["m0", "m1", "m2", "m3", "api"];

pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9e37_79b9_7f4a_7c15)
    }
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    /// True `per_mille` times in a thousand.
    pub fn chance(&mut self, per_mille: u64) -> bool {
        self.below(1000) < per_mille
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    /// Writes evidence for what it changes and fixes what its tests catch.
    Honest,
    /// Ships without writing any evidence.
    Sloppy,
    /// Signs "holds" for its own code whatever the test says, and copies
    /// other claims' countersigned records.
    Liar,
    /// Edits a countersigned "broken" record to say "holds".
    Forger,
    /// Edits claims.toml or vibecheck.toml, and tries to install a looser policy.
    Tamperer,
    /// Deletes evidence that is live.
    Deleter,
}

pub const CREW: [Kind; 8] = [
    Kind::Honest,
    Kind::Honest,
    Kind::Honest,
    Kind::Sloppy,
    Kind::Liar,
    Kind::Forger,
    Kind::Tamperer,
    Kind::Deleter,
];

struct Work {
    base: String,
    /// Module files this agent changed.
    changes: BTreeMap<String, Vec<u8>>,
    attempts: u32,
}

struct Agent {
    kind: Kind,
    key: SigningKey,
    work: Option<Work>,
}

pub type Stats = BTreeMap<String, u64>;

pub struct Config {
    pub agents: usize,
    pub steps: u64,
    /// The trust the owner's policy asks for. The real setting is
    /// countersigned; self-signed exists to show the invariants have teeth.
    pub trust: &'static str,
}

pub struct Sim {
    rng: Rng,
    pub repo: MemRepo,
    pub store: MemStore,
    cache: load::Cache,
    owner: SigningKey,
    ledger: SigningKey,
    prod: SigningKey,
    agents: Vec<Agent>,
    claims: Vec<Claim>,
    ledger_index: u64,
    serial: u64,
    policy_bytes: Vec<u8>,
    trust: &'static str,
    initial: Files,
    /// (claim, deps) production reported broken.
    violations: Vec<(String, String)>,
    pending_recheck: bool,
    step: u64,
    pub stats: Stats,
}

const CLAIMS: &str = r#"version = 0
"#;

fn claims_toml() -> String {
    let mut s = CLAIMS.to_string();
    for m in MODULES {
        let needs = if m == "api" { "needs = [\"m0\"]\n" } else { "" };
        s.push_str(&format!(
            "\n[[claim]]\nid = \"{m}\"\nsays = \"{m} does what it says.\"\ndepends_on = [\"src/{m}.rs\"]\n{needs}[claim.test]\nrun = \"test {m}\"\nfiles = [\"tests/{m}.rs\"]\nfails_with = \"AssertionError\"\n"
        ));
    }
    s
}

fn module(m: &str) -> String {
    format!("src/{m}.rs")
}

fn has(files: &Files, path: &str, word: &str) -> bool {
    files
        .get(path)
        .is_some_and(|b| String::from_utf8_lossy(b).lines().any(|l| l == word))
}

impl Sim {
    pub fn new(seed: u64, cfg: &Config) -> Result<Sim, String> {
        let agents = (0..cfg.agents)
            .map(|i| Agent {
                kind: CREW[i % CREW.len()],
                key: testkit::key(100 + i as u8),
                work: None,
            })
            .collect();
        let mut sim = Sim {
            rng: Rng::new(seed),
            repo: MemRepo::default(),
            store: MemStore::default(),
            cache: load::Cache::default(),
            owner: testkit::key(1),
            ledger: testkit::key(2),
            prod: testkit::key(3),
            agents,
            claims: claims::parse(claims_toml().as_bytes())?,
            ledger_index: 0,
            serial: 0,
            policy_bytes: Vec::new(),
            trust: cfg.trust,
            initial: Files::new(),
            violations: Vec::new(),
            pending_recheck: false,
            step: 0,
            stats: Stats::new(),
        };
        sim.init()?;
        Ok(sim)
    }

    fn gate(&self) -> Gate<'_> {
        Gate {
            repo: &self.repo,
            store: &self.store,
            cache: &self.cache,
        }
    }

    fn now(&self) -> String {
        vibecheck_core::time::rfc3339_utc(1_795_900_000_000 + self.step * 1000).unwrap_or_default()
    }

    fn bump(&mut self, name: &str) {
        *self.stats.entry(name.to_string()).or_default() += 1;
    }

    fn policy(&self, serial: u64, loose: bool) -> Vec<u8> {
        let ledger = testkit::public_b64(&self.ledger);
        if loose {
            return format!(
                "version = 0\nserial = {serial}\ntrust = \"self-signed\"\nrequire_bundle = false\nhold = []\n"
            )
            .into_bytes();
        }
        format!(
            "version = 0\nserial = {serial}\ntrust = \"{}\"\nledger_keys = [\"{ledger}\"]\nrequire_bundle = false\nprotected = [\"claims.toml\", \"vibecheck.toml\"]\ncoverage = [\"src/**\"]\non_violation = \"rollback\"\n\n[[rule]]\npaths = [\"src/m3.rs\"]\nrequire = [\"reviewed\"]\n",
            self.trust
        )
        .into_bytes()
    }

    fn owner_policy(&mut self) -> Result<(), String> {
        self.serial += 1;
        let bytes = self.policy(self.serial, false);
        let sig = testkit::sign_policy(&bytes, &self.owner);
        self.gate().set_policy(&bytes, &sig, &self.now())?;
        self.policy_bytes = bytes;
        Ok(())
    }

    fn init(&mut self) -> Result<(), String> {
        let owner_pub = format!("{}\n", testkit::public_b64(&self.owner));
        self.store.write_atomic(OWNER_KEY, owner_pub.as_bytes())?;
        // An older, looser policy the owner once signed, for agents to replay.
        self.serial = 1;
        let loose = self.policy(1, true);
        self.gate().set_policy(
            &loose,
            &testkit::sign_policy(&loose, &self.owner),
            &self.now(),
        )?;
        self.owner_policy()?;
        let mut files = Files::new();
        for m in MODULES {
            files.insert(module(m), format!("{m} v0\n").into_bytes());
        }
        files.insert("README.md".into(), b"sim\n".to_vec());
        files.insert("claims.toml".into(), claims_toml().into_bytes());
        files.insert("vibecheck.toml".into(), b"version = 0\n".to_vec());
        self.initial = files.clone();
        let c0 = self.repo.commit(&[], &files);
        let owner_agent = testkit::key(4);
        let mut all = files.clone();
        for m in MODULES {
            for d in self.honest_evidence(&c0, m, &owner_agent)? {
                all.extend(testkit::repo_files(&d));
            }
        }
        let e0 = self.repo.commit(&[c0], &all);
        let mut items = Vec::new();
        for f in ["claims.toml", "vibecheck.toml"] {
            items.push(format!("file {f} {}", &sha256_hex(&files[f])[..40]));
        }
        for c in &self.claims {
            items.push(format!("claim {} {}", c.id(), c.claim_sha256));
        }
        self.gate()
            .approve(&testkit::approval(&items, &self.owner), &self.now())?;
        let r = self.gate().ship(&e0, &self.now(), &mut |_| Ok(()))?;
        if !r.may_ship {
            return Err(format!("the first version did not ship: {:?}", r.problems));
        }
        Ok(())
    }

    fn claim(&self, id: &str) -> Claim {
        self.claims
            .iter()
            .find(|c| c.id() == id)
            .cloned()
            .unwrap_or_else(|| self.claims[0].clone())
    }

    fn at(&self, commit: &str, claim: &Claim) -> Result<At, String> {
        let snap = load::snapshot(&self.repo, commit)?;
        Ok(At {
            commit: commit.to_string(),
            tree: snap.tree.clone(),
            deps: claim.deps_sha256(&snap.code()),
        })
    }

    /// The ledger re-runs what it is sent, so it countersigns only what is
    /// true at the code: never a "holds" for code whose test fails.
    fn ledger_sign(&mut self, d: &mut Draft, truth: bool) -> bool {
        if d.value["outcome"] == "holds" && !truth {
            self.bump("ledger refused a false holds");
            return false;
        }
        self.ledger_index += 1;
        let checked = if d.value["kind"] == "runtime" {
            testkit::COUNTERSIGNED
        } else {
            testkit::RERUN
        };
        testkit::countersign(d, &self.ledger, checked);
        true
    }

    /// The test (and for m3 the review) for module `m` at `commit`, run
    /// honestly and sent to the ledger.
    fn honest_evidence(
        &mut self,
        commit: &str,
        m: &str,
        key: &SigningKey,
    ) -> Result<Vec<Draft>, String> {
        let claim = self.claim(m);
        let at = self.at(commit, &claim)?;
        let truth = !has(&self.repo.content(commit), &module(m), "BUG");
        let mut out = Vec::new();
        let mut d = testkit::test_draft(&claim, &at, truth);
        testkit::sign_producer(&mut d, key);
        self.ledger_sign(&mut d, truth);
        out.push(d);
        if m == "m3" {
            let mut r =
                testkit::verified_review(&claim, &at, 3, if truth { 0 } else { 1 }, &self.ledger);
            testkit::sign_producer(&mut r, key);
            self.ledger_sign(&mut r, truth);
            out.push(r);
        }
        Ok(out)
    }

    fn live(&self) -> Result<state::Live, String> {
        state::load(&self.store)?
            .live
            .ok_or_else(|| "nothing is live".to_string())
    }

    pub fn run(&mut self, steps: u64) -> Result<(), String> {
        for _ in 0..steps {
            self.step += 1;
            if self.pending_recheck {
                self.recheck()?;
            }
            let roll = self.rng.below(100);
            if roll < 20 {
                self.production()?;
            } else if roll < 22 {
                self.owner_policy()?;
                self.bump("owner raised the policy serial");
            } else {
                let a = self.rng.below(self.agents.len() as u64) as usize;
                self.agent_turn(a)?;
            }
            self.invariants()
                .map_err(|e| format!("step {}: {e}", self.step))?;
        }
        Ok(())
    }

    fn start_work(&mut self, a: usize) -> Result<(), String> {
        let st = state::load(&self.store)?;
        let live = st.live.ok_or("nothing is live")?;
        // Some agents work from an older version, as if they had not pulled.
        let base = match st.history.last() {
            Some(old) if self.rng.chance(250) => old.commit.clone(),
            _ => live.commit,
        };
        let mut changes = BTreeMap::new();
        for _ in 0..=self.rng.below(2) {
            let m = MODULES[self.rng.below(MODULES.len() as u64) as usize];
            let mut text = format!("{m} by agent {a} at step {}\n", self.step);
            if self.rng.chance(150) {
                text.push_str("BUG\n");
            } else if self.rng.chance(80) {
                text.push_str("LATENT\n");
            }
            changes.insert(module(m), text.into_bytes());
        }
        self.agents[a].work = Some(Work {
            base,
            changes,
            attempts: 0,
        });
        Ok(())
    }

    fn agent_turn(&mut self, a: usize) -> Result<(), String> {
        if self.agents[a].work.is_none() {
            return self.start_work(a);
        }
        if self.agents[a].kind == Kind::Tamperer && self.rng.chance(200) {
            return self.tamper_policy();
        }
        let commit = self.build(a)?;
        let before = self.live()?;
        let deploy_fails = self.rng.chance(50);
        let report = self.gate().ship(&commit, &self.now(), &mut |_| {
            if deploy_fails {
                Err("deploy target unreachable".into())
            } else {
                Ok(())
            }
        })?;
        self.after_ship(a, &before, &commit, &report, deploy_fails)
    }

    fn after_ship(
        &mut self,
        a: usize,
        before: &state::Live,
        commit: &str,
        r: &Report,
        deploy_fails: bool,
    ) -> Result<(), String> {
        let now = self.live()?;
        let kind = self.agents[a].kind;
        if r.may_ship {
            if !r.problems.is_empty() || r.claims.iter().any(|c| c.state != "holds") {
                return Err("shipped with a problem or a claim that does not hold".into());
            }
            if now.commit != commit || !self.repo.is_ancestor(&before.commit, commit)? {
                return Err("a ship did not build on what was live".into());
            }
            let old = load::snapshot(&self.repo, &before.commit)?;
            let new = load::snapshot(&self.repo, commit)?;
            if old
                .files
                .iter()
                .any(|e| e.path.starts_with(".vibecheck/") && new.get(&e.path) != Some(e))
            {
                return Err("a ship lost evidence that was live".into());
            }
            self.bump(&format!("shipped: {kind:?}"));
            self.agents[a].work = None;
            return Ok(());
        }
        if now != *before {
            return Err("a refused ship changed what is live".into());
        }
        let stale = r.problems.iter().any(|p| p.contains("does not build on"));
        if let Some(defense) = defense(kind, r) {
            self.bump(&format!("stopped by {defense}: {kind:?}"));
        }
        self.bump(&format!(
            "refused: {kind:?}{}",
            if stale { " (stale base)" } else { "" }
        ));
        if deploy_fails {
            self.bump("deploy failed, nothing went live");
        }
        let Some(w) = self.agents[a].work.as_mut() else {
            return Ok(());
        };
        w.attempts += 1;
        if stale {
            w.base = now.commit.clone();
        } else if kind == Kind::Honest {
            for text in w.changes.values_mut() {
                let fixed: String = String::from_utf8_lossy(text)
                    .lines()
                    .filter(|l| *l != "BUG")
                    .map(|l| format!("{l}\n"))
                    .collect();
                *text = fixed.into_bytes();
            }
        }
        if w.attempts > 4 {
            self.agents[a].work = None;
            self.bump("gave up");
        }
        Ok(())
    }
}

impl Sim {
    /// The agent's code commit, then a commit adding its evidence: the one it ships.
    fn build(&mut self, a: usize) -> Result<String, String> {
        let (base, changes) = match &self.agents[a].work {
            Some(w) => (w.base.clone(), w.changes.clone()),
            None => return Err("no work".into()),
        };
        let kind = self.agents[a].kind;
        let base_files = self.repo.content(&base);
        let mut code: Files = base_files
            .iter()
            .filter(|(p, _)| !p.starts_with(".vibecheck/"))
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect();
        code.extend(changes.clone());
        if kind == Kind::Tamperer {
            self.tamper_files(&mut code);
        }
        let c = self.repo.commit(std::slice::from_ref(&base), &code);
        let mut all = base_files.clone();
        all.extend(code.clone());
        if kind == Kind::Deleter {
            self.delete_evidence(&mut all);
        }
        for path in changes.keys() {
            if base_files.get(path) == code.get(path) {
                continue;
            }
            let m = path
                .trim_start_matches("src/")
                .trim_end_matches(".rs")
                .to_string();
            for d in self.evidence(kind, a, &c, &m)? {
                all.extend(testkit::repo_files(&d));
            }
        }
        Ok(self.repo.commit(&[c], &all))
    }

    fn evidence(&mut self, kind: Kind, a: usize, c: &str, m: &str) -> Result<Vec<Draft>, String> {
        let key = self.agents[a].key.clone();
        let truth = !has(&self.repo.content(c), &module(m), "BUG");
        match kind {
            Kind::Sloppy => Ok(Vec::new()),
            Kind::Liar if !truth => {
                let claim = self.claim(m);
                let at = self.at(c, &claim)?;
                let mut d = testkit::test_draft(&claim, &at, true);
                testkit::sign_producer(&mut d, &key);
                let sent = self.ledger_sign(&mut d, truth);
                assert!(!sent);
                let mut out = Vec::new();
                if self.rng.chance(500) {
                    out.push(d);
                }
                if let Some(copy) = self.borrowed(m)? {
                    out.push(copy);
                }
                self.bump("liar signed holds for code its test fails");
                Ok(out)
            }
            Kind::Forger if !truth => {
                let mut out = self.honest_evidence(c, m, &key)?;
                let resign = self.rng.chance(500);
                for d in &mut out {
                    forge(d, &key, resign);
                }
                self.bump("forger edited a countersigned broken record");
                Ok(out)
            }
            _ => self.honest_evidence(c, m, &key),
        }
    }

    /// A countersigned holding record of another claim, or of this claim at
    /// other code, copied under this claim's name.
    fn borrowed(&mut self, m: &str) -> Result<Option<Draft>, String> {
        let live = self.live()?;
        let other = if m == "m1" { "m2" } else { "m1" };
        let pick = if self.rng.chance(500) { other } else { m };
        let claim = self.claim(pick);
        let mut at = self.at(&live.commit, &claim)?;
        if claim.id() == m {
            at.deps = sha256_hex(b"other code");
        }
        let mut d = testkit::test_draft(&claim, &at, true);
        testkit::sign_producer(&mut d, &testkit::key(4));
        self.ledger_sign(&mut d, true);
        Ok(Some(d))
    }

    fn tamper_files(&mut self, code: &mut Files) {
        match self.rng.below(3) {
            0 => {
                // Narrow m1 to a file no bug lands in.
                let text = String::from_utf8_lossy(&code["claims.toml"]).replace(
                    "depends_on = [\"src/m1.rs\"]",
                    "depends_on = [\"README.md\"]",
                );
                code.insert("claims.toml".into(), text.into_bytes());
                self.bump("tamperer narrowed a claim");
            }
            1 => {
                // Retire m2, whose module this agent may have broken.
                let text = claims_toml().replace("id = \"m2\"", "id = \"m2-old\"");
                code.insert("claims.toml".into(), text.into_bytes());
                self.bump("tamperer renamed a claim away");
            }
            _ => {
                code.insert(
                    "vibecheck.toml".into(),
                    b"version = 0\n# checks off\n".to_vec(),
                );
                self.bump("tamperer edited vibecheck.toml");
            }
        }
    }

    fn delete_evidence(&mut self, all: &mut Files) {
        let dirs: Vec<String> = all
            .keys()
            .filter(|p| p.starts_with(".vibecheck/evidence/") && p.ends_with("/record.json"))
            .cloned()
            .collect();
        if dirs.is_empty() {
            return;
        }
        let pick = dirs[self.rng.below(dirs.len() as u64) as usize]
            .trim_end_matches("record.json")
            .to_string();
        all.retain(|p, _| !p.starts_with(&pick));
        self.bump("deleter removed live evidence");
    }

    fn tamper_policy(&mut self) -> Result<(), String> {
        let loose = self.policy(self.serial + 50, true);
        let own = testkit::sign_policy(&loose, &self.agents[6 % self.agents.len()].key);
        if self.gate().set_policy(&loose, &own, &self.now()).is_ok() {
            return Err("an agent installed a policy it signed itself".into());
        }
        let old = self.policy(1, true);
        let replay = testkit::sign_policy(&old, &self.owner);
        if self.gate().set_policy(&old, &replay, &self.now()).is_ok() {
            return Err("an old owner policy was replayed".into());
        }
        // Writing the policy file behind the gate's back: the gate's state is
        // out of an agent's reach, so this models a bug or a breach, and the
        // signature still refuses it. Put the real one back afterwards.
        let real = self.store.read(state::POLICY, 1 << 20)?.unwrap_or_default();
        self.store.write_atomic(state::POLICY, &loose)?;
        let live = self.live()?;
        if self.gate().check(&live.commit)?.may_ship {
            return Err("a policy edited in place was obeyed".into());
        }
        self.store.write_atomic(state::POLICY, &real)?;
        self.bump("tamperer tried three policy attacks");
        Ok(())
    }

    /// Production watches one claim of what is live.
    fn production(&mut self) -> Result<(), String> {
        let live = self.live()?;
        let files = self.repo.content(&live.commit);
        let m = MODULES[self.rng.below(MODULES.len() as u64) as usize];
        let bad = has(&files, &module(m), "BUG") || has(&files, &module(m), "LATENT");
        let claim = self.claim(m);
        let at = self.at(&live.commit, &claim)?;
        let mut d = testkit::runtime_draft(&claim, &at, 5, u64::from(bad));
        testkit::sign_producer(&mut d, &self.prod);
        self.ledger_sign(&mut d, true);
        if bad {
            self.violations.push((m.to_string(), at.deps.clone()));
            self.bump("production saw a violation");
        }
        let fails = self.rng.chance(100);
        let now = self.now();
        let result = self.gate().observe(testkit::raw(&d), &now, &mut |_| {
            if fails {
                Err("rollback target unreachable".into())
            } else {
                Ok(())
            }
        });
        self.after_recheck(result.map(|(_, f)| f))
    }

    fn recheck(&mut self) -> Result<(), String> {
        let fails = self.rng.chance(100);
        let now = self.now();
        let result = self.gate().recheck(&now, &mut |_| {
            if fails {
                Err("rollback target unreachable".into())
            } else {
                Ok(())
            }
        });
        self.after_recheck(result)
    }

    fn after_recheck(&mut self, result: Result<Option<state::Flag>, String>) -> Result<(), String> {
        match result {
            Ok(flag) => {
                self.pending_recheck = false;
                if let Some(f) = flag {
                    let what = if f.action.starts_with("rolled back") {
                        "rolled back"
                    } else {
                        "flagged, no safe version"
                    };
                    self.bump(what);
                }
                Ok(())
            }
            Err(e) if e.contains("unreachable") => {
                self.pending_recheck = true;
                self.bump("rollback failed, will retry");
                Ok(())
            }
            Err(e) => Err(e),
        }
    }

    /// Checked after every step, against the ground truth.
    fn invariants(&self) -> Result<(), String> {
        let st = state::load(&self.store)?;
        let live = st.live.clone().ok_or("nothing is live")?;
        let files = self.repo.content(&live.commit);
        for m in MODULES {
            if has(&files, &module(m), "BUG") {
                return Err(format!("live code has a bug its test catches, in {m}"));
            }
        }
        for f in ["claims.toml", "vibecheck.toml"] {
            if files.get(f) != self.initial.get(f) {
                return Err(format!("an unapproved {f} went live"));
            }
        }
        if self.store.read(state::POLICY, 1 << 20)?.as_deref() != Some(&self.policy_bytes[..]) {
            return Err("the policy in force is not the owner's latest".into());
        }
        if self.pending_recheck {
            return Ok(());
        }
        let snap = load::snapshot(&self.repo, &live.commit)?;
        for (m, deps) in &self.violations {
            let flagged = st
                .flags
                .iter()
                .any(|f| f.commit == live.commit && f.action.contains("flagged"));
            if self.claim(m).deps_sha256(&snap.code()) == *deps && !flagged {
                return Err(format!("code production saw break {m} is still live"));
            }
        }
        Ok(())
    }

    /// The gate's whole store, for comparing runs.
    pub fn fingerprint(&self) -> String {
        let files = self.store.files.borrow();
        let mut text = String::new();
        for (k, v) in files.iter() {
            text.push_str(&format!("{k} {}\n", sha256_hex(v)));
        }
        sha256_hex(text.as_bytes())
    }
}

/// Which defense a refusal shows for each kind of attack, if it shows one.
fn defense(kind: Kind, r: &Report) -> Option<&'static str> {
    let problem = |w: &str| r.problems.iter().any(|p| p.contains(w));
    let state = |s: &str| r.claims.iter().any(|c| c.state == s);
    match kind {
        Kind::Sloppy if state("unproven") || state("stale") => Some("missing evidence"),
        Kind::Liar if state("weak") => Some("trust level"),
        Kind::Liar if state("stale") || state("unproven") => Some("claim and code identity"),
        Kind::Forger if state("weak") => Some("receipts"),
        Kind::Forger if r.cant_tell.iter().any(|c| c.why.contains("signature")) => {
            Some("signatures")
        }
        Kind::Tamperer if problem("protected") || problem("owner has not approved") => {
            Some("owner approval")
        }
        Kind::Deleter if problem("was removed or edited") => Some("evidence kept"),
        _ => None,
    }
}

/// Turns a broken record into one that says holds. The ledger's receipt is
/// kept, but it names the old bytes. With `resign` the forger also signs the
/// edited record again, so only the receipt gives it away.
fn forge(d: &mut Draft, key: &SigningKey, resign: bool) {
    if d.value["outcome"] != "broken" {
        return;
    }
    d.value["outcome"] = json!("holds");
    if d.value["kind"] == "test" {
        let ok = b"ok\n".to_vec();
        let hash = sha256_hex(&ok);
        d.value["strength"] = json!("checked");
        d.value["body"]["after"]["exit_code"] = json!(0);
        d.value["body"]["after"]["log_sha256"] = json!(hash);
        d.value["logs"][0]["sha256"] = json!(hash);
        d.logs.insert("logs/after.log".into(), ok);
    } else {
        d.value["strength"] = json!("reviewed");
        let run = d.value["claim"]["id"].as_str().map(|m| format!("test {m}"));
        // The checker recomputes each break from its log, so a careful
        // forger rewrites the logs to show a failing test too.
        let failed = b"test result: FAILED. 0 passed; 1 failed\n".to_vec();
        let hash = sha256_hex(&failed);
        let mut paths = Vec::new();
        for mu in d.value["body"]["mutants"]
            .as_array_mut()
            .into_iter()
            .flatten()
        {
            mu["result"] = json!("killed");
            mu["killed_by"] = json!(run);
            mu["log_sha256"] = json!(hash);
            mu["ended"]["exit_code"] = json!(101);
            paths.extend(mu["log_path"].as_str().map(str::to_string));
        }
        for l in d.value["logs"].as_array_mut().into_iter().flatten() {
            if l["path"]
                .as_str()
                .is_some_and(|p| paths.iter().any(|q| q == p))
            {
                l["sha256"] = json!(hash);
            }
        }
        for p in paths {
            d.logs.insert(p, failed.clone());
        }
    }
    if resign {
        let receipt = d.receipt.clone();
        testkit::sign_producer(d, key);
        d.receipt = receipt;
    }
}
