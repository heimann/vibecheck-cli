//! Producing records: runs a claim's checker in a clean worktree of the
//! committed code, builds and signs the record, and stores it with its log
//! under `.vibecheck/evidence/<claim id>/<record sha256>/`. Also reads the
//! stored records back for `status`.

use std::collections::BTreeMap;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use serde_json::Value;
use vibecheck_core::bundle::StepRecord;
use vibecheck_core::digest::sha256_hex;

use crate::claims::{self, Claim, Proof};
use crate::git::Repo;
use crate::record::{
    deps_sha256, file_bytes, kind_label, not_proven, recompute, record_sha256, sign_record,
    Checker, ClaimRef, FunctionResult, ProducedBy, ProofBody, Record, Subject, TestBody, Verdict,
    LOG_PATH, MAX_LOG_BYTES, RECORD_FILE, SCHEMA, VERUS_TRUSTS,
};
use crate::statement::{self, Source, Statement};
use crate::status::{Current, Found};
use crate::verus_log;

pub const TOOL: &str = concat!("vibecheck-proof ", env!("CARGO_PKG_VERSION"));
/// Everything else is scrubbed from the checker's environment.
pub const ENV_PASS: &[&str] = &["PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME"];
pub const EVIDENCE_DIR: &str = ".vibecheck/evidence";
pub const MAX_RECORDS_PER_CLAIM: usize = 4096;

fn io<E: std::fmt::Display>(what: &str) -> impl Fn(E) -> String + '_ {
    move |e| format!("{what}: {e}")
}

pub fn load_claims(repo: &Repo, commit: &str, path: &str) -> Result<Option<Vec<Claim>>, String> {
    match repo.file_at(commit, path)? {
        None => Ok(None),
        Some(text) => claims::parse(&text).map(Some),
    }
}

/// The claim's hashes and input files at `commit`: `depends_on` plus
/// `test.files`, as contract 1 defines `deps_sha256`.
pub fn current(repo: &Repo, commit: &str, c: &Claim) -> Result<Current, String> {
    let mut patterns = c.depends_on.clone();
    if let Some(t) = &c.test {
        patterns.extend(t.files.iter().cloned());
    }
    let inputs = repo.inputs(commit, &patterns)?;
    Ok(Current {
        claim_sha256: c.claim_sha256()?,
        deps_sha256: deps_sha256(&inputs),
        inputs,
    })
}

/// The package name in `<crate_dir>/Cargo.toml` at `commit`.
pub fn package_name(repo: &Repo, commit: &str, crate_dir: &str) -> Result<String, String> {
    let manifest_path = format!("{}/Cargo.toml", crate_dir);
    let manifest = repo
        .file_at(commit, &manifest_path)?
        .ok_or(format!("{manifest_path} does not exist at this commit"))?;
    let manifest: toml::Value = toml::from_str(&manifest).map_err(io(&manifest_path))?;
    let name: String = manifest
        .get("package")
        .and_then(|p| p.get("name"))
        .and_then(toml::Value::as_str)
        .ok_or(format!("{manifest_path} has no package name"))?
        .to_string();
    Ok(name)
}

/// The claim's second witness (contract 8): a test written from the
/// sentence, by convention `<crate>/tests/<claim id>.rs`, so it lies inside
/// the crate the claim depends on and shares its `deps_sha256`. The command
/// fails unless at least one test in that file ran and passed.
pub fn witness_command(repo: &Repo, commit: &str, c: &Claim) -> Result<Option<String>, String> {
    let Some(p) = &c.proof else { return Ok(None) };
    let path = format!("{}/tests/{}.rs", p.crate_dir.trim_end_matches('/'), c.id);
    if repo.file_at(commit, &path)?.is_none() {
        return Ok(None);
    }
    let package = package_name(repo, commit, &p.crate_dir)?;
    Ok(Some(format!(
        "out=$(cargo test --locked -p {package} --test {} 2>&1); s=$?; echo \"$out\"; [ $s -eq 0 ] && echo \"$out\" | grep -Eq 'test result: ok. [1-9][0-9]* passed'",
        c.id
    )))
}

pub const WITNESS_INDEPENDENT: &str =
    "that this test was written independently of the proof's definitions (self-reported)";

/// The statement the claim's functions prove at `commit`, and the parts of
/// the crate Verus does not check.
pub fn statement_at(
    repo: &Repo,
    commit: &str,
    p: &Proof,
) -> Result<(Statement, Vec<String>), String> {
    let name = package_name(repo, commit, &p.crate_dir)?.replace('-', "_");
    let src = format!("{}/src/", p.crate_dir);
    let mut texts = Vec::new();
    for f in repo.inputs(commit, &[format!("{src}**/*.rs")])? {
        let text = repo.file_at(commit, &f.path)?.unwrap_or_default();
        let rel = f.path.strip_prefix(&src).unwrap_or(&f.path).to_string();
        let module = statement::module_of(&rel).ok_or(format!("odd source path {}", f.path))?;
        texts.push((f.path, module, text));
    }
    let sources: Vec<Source> = texts
        .iter()
        .map(|(path, module, text)| Source {
            path,
            module: module.clone(),
            text,
        })
        .collect();
    let st = statement::extract(&name, &sources, &p.functions)?;
    let mut unchecked = Vec::new();
    for (path, _, text) in &texts {
        let ranges: Vec<String> = statement::unchecked_lines(text)
            .iter()
            .map(|(a, b)| {
                if a == b {
                    a.to_string()
                } else {
                    format!("{a}-{b}")
                }
            })
            .collect();
        if !ranges.is_empty() {
            unchecked.push(format!(
                "that the code outside verus! in {path}, lines {}, is correct (Verus does not check it)",
                ranges.join(", ")
            ));
        }
    }
    Ok((st, unchecked))
}

/// A detached worktree of one commit in a fresh temp directory, removed on drop.
pub struct Worktree<'a> {
    repo: &'a Repo,
    pub base: PathBuf,
    pub path: PathBuf,
}

impl<'a> Worktree<'a> {
    pub fn add(repo: &'a Repo, commit: &str) -> Result<Worktree<'a>, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let base =
            std::env::temp_dir().join(format!("vibecheck-proof-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(base.join("logs")).map_err(io("cannot make a temp directory"))?;
        let path = base.join("tree");
        let p = path.to_string_lossy().into_owned();
        repo.git(&["worktree", "add", "--detach", "--quiet", &p, commit])?;
        // Records are not part of the code they attest; nothing in a check
        // may read them.
        if let Err(e) = std::fs::remove_dir_all(path.join(".vibecheck")) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("cannot clear .vibecheck in the worktree: {e}"));
            }
        }
        Ok(Worktree { repo, base, path })
    }
}

impl Drop for Worktree<'_> {
    fn drop(&mut self) {
        let p = self.path.to_string_lossy().into_owned();
        if let Err(e) = self.repo.git(&["worktree", "remove", "--force", &p]) {
            eprintln!("vibecheck-proof: worktree left at {p}: {e}");
        }
        if std::fs::remove_dir_all(&self.base).is_err() {
            eprintln!(
                "vibecheck-proof: temp directory left at {}",
                self.base.display()
            );
        }
    }
}

pub struct Ran {
    pub step: StepRecord,
    pub log: Vec<u8>,
}

fn kill_group(pid: u32) {
    let group = format!("-{pid}");
    if Command::new("kill")
        .args(["-KILL", "--", &group])
        .status()
        .is_err()
    {
        eprintln!("vibecheck-proof: could not kill process group {pid}");
    }
}

/// Runs `command` with `sh -c` in `dir`, with a scrubbed environment, its
/// output in `log_path`, killed (with its children) at the timeout or log bound.
pub fn run_step(
    dir: &Path,
    kind: &str,
    command: &str,
    timeout_secs: u64,
    extra_env: &[(&str, String)],
    log_path: &Path,
) -> Result<Ran, String> {
    let out = std::fs::File::create(log_path).map_err(io("cannot create the log"))?;
    let err = out.try_clone().map_err(io("cannot open the log"))?;
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command).current_dir(dir).env_clear();
    cmd.stdin(Stdio::null())
        .stdout(out)
        .stderr(err)
        .process_group(0);
    for k in ENV_PASS {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let start = Instant::now();
    let mut child = cmd.spawn().map_err(io("cannot start the checker"))?;
    let (mut timed_out, mut over) = (false, false);
    let status = loop {
        if let Some(s) = child
            .try_wait()
            .map_err(io("cannot wait for the checker"))?
        {
            break s;
        }
        timed_out = start.elapsed() > Duration::from_secs(timeout_secs);
        over = std::fs::metadata(log_path).map_or(0, |m| m.len()) > MAX_LOG_BYTES as u64;
        if timed_out || over {
            kill_group(child.id());
            break child.wait().map_err(io("cannot wait for the checker"))?;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let log = std::fs::read(log_path).map_err(io("cannot read the log"))?;
    let step = StepRecord {
        id: kind.to_string(),
        kind: kind.to_string(),
        command: command.to_string(),
        required: true,
        exit_code: status.code(),
        signal: status.signal(),
        timed_out,
        log_limit_exceeded: over || log.len() > MAX_LOG_BYTES,
        duration_ms: u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX),
        log_path: LOG_PATH.to_string(),
        log_sha256: sha256_hex(&log),
    };
    Ok(Ran { step, log })
}

fn test_body(ran: &Ran) -> Result<Value, String> {
    serde_json::to_value(TestBody {
        after: ran.step.clone(),
        before: None,
        fails_with: None,
        matched_line: None,
    })
    .map_err(io("cannot encode the body"))
}

fn proof_body(
    repo: &Repo,
    commit: &str,
    p: &Proof,
    ran: &Ran,
    cur: &Current,
) -> Result<(Value, Vec<String>), String> {
    let (st, unchecked) = statement_at(repo, commit, p)?;
    let report = verus_log::read(&String::from_utf8_lossy(&ran.log));
    let checker = match &report {
        Ok(r) => Checker {
            name: "verus".into(),
            version: r.version.clone(),
            commit: r.commit.clone(),
            strict: r.strict,
            success: r.success,
            verified: r.verified,
            errors: r.errors,
        },
        Err(_) => Checker {
            name: "verus".into(),
            version: String::new(),
            commit: String::new(),
            strict: false,
            success: false,
            verified: 0,
            errors: 0,
        },
    };
    let functions = p
        .functions
        .iter()
        .map(|f| FunctionResult {
            name: f.clone(),
            proved: report.as_ref().is_ok_and(|r| r.proved(f)),
        })
        .collect();
    let mut assumed: Vec<String> = VERUS_TRUSTS.iter().map(ToString::to_string).collect();
    assumed.extend(p.assumes.iter().cloned());
    assumed.extend(st.caller_obligations.iter().cloned());
    let mut extra = assumed.clone();
    extra.extend(unchecked.iter().cloned());
    let body = ProofBody {
        after: ran.step.clone(),
        checker,
        functions,
        statement: st.text,
        statement_sha256: st.sha256,
        statement_pinned: p.statement_sha256.clone(),
        assumed,
        unchecked,
        inputs: cur.inputs.clone(),
    };
    Ok((
        serde_json::to_value(body).map_err(io("cannot encode the body"))?,
        extra,
    ))
}

pub fn now_rfc3339() -> String {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0));
    vibecheck_core::time::rfc3339_utc(ms).unwrap_or_default()
}

pub struct Producer<'a> {
    pub repo: &'a Repo,
    pub commit: String,
    pub base_commit: Option<String>,
    pub session: Option<String>,
    pub key: SigningKey,
}

impl Producer<'_> {
    pub fn record(&self, c: &Claim, ran: &Ran) -> Result<(Record, Verdict), String> {
        let cur = current(self.repo, &self.commit, c)?;
        let test = c.test.as_ref().ok_or("the claim has no test to run")?;
        let (body, extra) = match (&c.proof, test.kind.as_str()) {
            (Some(p), "proof") => proof_body(self.repo, &self.commit, p, ran, &cur)?,
            (None, "test") => (test_body(ran)?, vec![]),
            (_, k) => return Err(format!("vibecheck-proof does not produce {k:?} evidence")),
        };
        self.build(c, cur, &test.kind, body, extra, ran)
    }

    /// The test record for a proof claim's second witness.
    pub fn witness(&self, c: &Claim, ran: &Ran) -> Result<(Record, Verdict), String> {
        let cur = current(self.repo, &self.commit, c)?;
        let extra = vec![WITNESS_INDEPENDENT.to_string()];
        self.build(c, cur, "test", test_body(ran)?, extra, ran)
    }

    fn build(
        &self,
        c: &Claim,
        cur: Current,
        kind: &str,
        body: Value,
        mut extra: Vec<String>,
        ran: &Ran,
    ) -> Result<(Record, Verdict), String> {
        if c.narrowed() {
            extra.push("that depends_on lists everything it depends on".into());
        }
        let verdict = recompute(kind, &body, &String::from_utf8_lossy(&ran.log))?;
        let mut r = Record {
            schema: SCHEMA.into(),
            kind: kind.to_string(),
            claim: ClaimRef {
                id: c.id.clone(),
                claim_sha256: cur.claim_sha256,
                says: c.says.clone(),
            },
            subject: Subject {
                repo: self.repo.remote_url(),
                commit: self.commit.clone(),
                tree_hash: self.repo.tree_hash(&self.commit)?,
                base_commit: self.base_commit.clone(),
                deps_sha256: cur.deps_sha256,
            },
            outcome: verdict.outcome.into(),
            strength: verdict.strength.or(kind_label(kind)).map(str::to_string),
            produced_by: ProducedBy {
                role: "agent".into(),
                tool: TOOL.into(),
                session: self.session.clone(),
            },
            produced_at: now_rfc3339(),
            body,
            logs: vec![crate::record::LogRef {
                path: LOG_PATH.into(),
                sha256: sha256_hex(&ran.log),
            }],
            not_proven: not_proven(kind, &extra),
            signatures: vec![],
        };
        sign_record(&mut r, &self.key)?;
        Ok((r, verdict))
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write as _;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::File::create(&tmp).map_err(io("cannot write"))?;
    f.write_all(bytes)
        .and_then(|()| f.sync_all())
        .map_err(io("cannot write"))?;
    std::fs::rename(&tmp, path).map_err(io("cannot rename"))
}

/// Stores a record with its log; returns its directory relative to the root.
pub fn store(root: &Path, r: &Record, log: &[u8]) -> Result<String, String> {
    let rel = format!("{EVIDENCE_DIR}/{}/{}", r.claim.id, record_sha256(r)?);
    let dir = root.join(&rel);
    std::fs::create_dir_all(dir.join("logs")).map_err(io("cannot make the record directory"))?;
    write_atomic(&dir.join(LOG_PATH), log)?;
    write_atomic(&dir.join(RECORD_FILE), &file_bytes(r)?)?;
    Ok(rel)
}

/// What a stored record must also match beyond its own checks.
pub struct Expect<'a> {
    pub claim: &'a Claim,
    pub current: &'a Current,
    /// The statement the claim's functions prove here, for proof claims.
    pub statement: Option<&'a Result<String, String>>,
}

pub fn check_dir(dir: &Path, name: &str, e: &Expect) -> Result<(Record, Verdict), String> {
    let bytes = std::fs::read(dir.join(RECORD_FILE)).map_err(io("cannot read record.json"))?;
    let log_of = |p: &str| {
        let safe = !p.starts_with('/') && p.split('/').all(|s| !s.is_empty() && s != "..");
        safe.then(|| std::fs::read(dir.join(p)).ok()).flatten()
    };
    let (r, v) = crate::record::check(&bytes, &log_of)?;
    if sha256_hex(&bytes) != name {
        return Err("its directory is not named for its hash".into());
    }
    if r.claim.id != e.claim.id {
        return Err(format!(
            "it is filed under {} but is about {}",
            e.claim.id, r.claim.id
        ));
    }
    let same_claim = r.claim.claim_sha256 == e.current.claim_sha256;
    let same_deps = r.subject.deps_sha256 == e.current.deps_sha256;
    if r.kind == "proof" && same_claim && same_deps {
        let b: ProofBody = serde_json::from_value(r.body.clone()).map_err(io("proof body"))?;
        let names: Vec<&String> = b.functions.iter().map(|f| &f.name).collect();
        let want: Vec<&String> = e.claim.proof.iter().flat_map(|p| &p.functions).collect();
        if names != want {
            return Err("it proves different functions than the claim names".into());
        }
        match e.statement {
            Some(Ok(s)) if *s == b.statement_sha256 => {}
            Some(Ok(_)) => return Err("its statement is not what this code states".into()),
            Some(Err(err)) => return Err(format!("cannot read the statement here: {err}")),
            None => return Err("no statement to compare against".into()),
        }
    }
    Ok((r, v))
}

pub fn load_found(root: &Path, e: &Expect) -> Vec<Found> {
    let rel = format!("{EVIDENCE_DIR}/{}", e.claim.id);
    let Ok(entries) = std::fs::read_dir(root.join(&rel)) else {
        return vec![];
    };
    let mut out: Vec<Found> = Vec::new();
    for entry in entries.flatten().take(MAX_RECORDS_PER_CLAIM) {
        let name = entry.file_name().to_string_lossy().into_owned();
        out.push(Found {
            dir: format!("{rel}/{name}"),
            checked: check_dir(&entry.path(), &name, e),
        });
    }
    out.sort_by(|a, b| a.dir.cmp(&b.dir));
    out
}

/// Runs each selected claim's checker once per distinct command, and
/// stores one record per claim. Returns (claim id, record dir, verdict).
pub fn produce(p: &Producer, claims: &[&Claim]) -> Result<Vec<(String, String, Verdict)>, String> {
    let wt = Worktree::add(p.repo, &p.commit)?;
    let mut runs: BTreeMap<String, Ran> = BTreeMap::new();
    let mut out = Vec::new();
    for (n, c) in claims.iter().enumerate() {
        let test = c
            .test
            .as_ref()
            .ok_or(format!("claim {} has no test", c.id))?;
        if !runs.contains_key(&test.run) {
            eprintln!("vibecheck-proof: running {:?} for {}", test.run, c.id);
            let mut env = Vec::new();
            if test.kind == "test" {
                let cache = p.repo.root.join("target/vibecheck-proof-tests");
                env.push(("CARGO_TARGET_DIR", cache.to_string_lossy().into_owned()));
            }
            let log = wt.base.join(format!("logs/{n}.log"));
            let ran = run_step(
                &wt.path,
                &test.kind,
                &test.run,
                test.timeout_secs,
                &env,
                &log,
            )?;
            runs.insert(test.run.clone(), ran);
        }
        let ran = runs.get(&test.run).ok_or("lost a run")?;
        let (r, v) = p.record(c, ran)?;
        let dir = store(&p.repo.root, &r, &ran.log)?;
        out.push((c.id.clone(), dir, v));
        if let Some(cmd) = witness_command(p.repo, &p.commit, c)? {
            eprintln!("vibecheck-proof: running the second witness for {}", c.id);
            let log = wt.base.join(format!("logs/{n}-witness.log"));
            let env = [(
                "CARGO_TARGET_DIR",
                p.repo
                    .root
                    .join("target/vibecheck-proof-tests")
                    .to_string_lossy()
                    .into_owned(),
            )];
            let ran = run_step(&wt.path, "test", &cmd, test.timeout_secs, &env, &log)?;
            let (r, v) = p.witness(c, &ran)?;
            let dir = store(&p.repo.root, &r, &ran.log)?;
            out.push((format!("{} (witness)", c.id), dir, v));
        }
    }
    Ok(out)
}
