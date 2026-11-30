//! A ledger retries a re-run that could not run, so one run can have several
//! re-run receipts; `vibecheck submit` overwrites `receipt.json` with each,
//! and git keeps the earlier ones. The audit pack decides the run by the
//! later answer (a disagreement always counts as failed), an earlier
//! "could not run" never hides it, every earlier attempt is carried and
//! named in the report, and the pack's own checker refuses a pack that
//! leaves a failed attempt out of its count. Needs python3 and git.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::let_underscore_must_use
)]
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::digest::{base64_encode, sha256_hex};
use vibecheck_core::keys::{
    encode_public_key, encode_signing_key, key_id, sign, signing_key_from_seed,
};
use vibecheck_core::receipt::{RERUN_ENTRY_SCHEMA, SCHEMA, TREE_HEAD_SCHEMA, WORDS};

const LEDGER_SEED: [u8; 32] = [7; 32];
const EXPORTER_SEED: [u8; 32] = [9; 32];
const CHECKED: &[&str] = &[
    "canonical_form",
    "producer_signature",
    "outcome_recomputed",
    "logs_hashed",
];

fn claim(ok: bool, what: &str) {
    assert!(ok, "CLAIM-FAILED: {what}");
}

fn signed(mut v: Value) -> Value {
    let k = &signing_key_from_seed(LEDGER_SEED);
    v["signature"] = json!({"alg": "ed25519", "key_id": key_id(&k.verifying_key()),
        "public_key": encode_public_key(&k.verifying_key()).trim_end(), "sig": ""});
    v["signature"]["sig"] = sign(k, &signing_bytes(&v).unwrap()).into();
    v
}

/// A pinned ledger's re-run receipt for `doc` with this outcome, the `n`th attempt.
fn receipt(doc: &[u8], outcome: &str, n: usize) -> Vec<u8> {
    let k = &signing_key_from_seed(LEDGER_SEED);
    let d: Value = serde_json::from_slice(doc).unwrap();
    let s = &d["subject"];
    let mut checked: Vec<&str> = CHECKED.to_vec();
    if outcome == "agrees" {
        checked.push("re_ran");
    }
    let at = format!("2026-11-29T00:0{n}:00Z");
    let mut entry = json!({
        "schema": RERUN_ENTRY_SCHEMA,
        "document_sha256": sha256_hex(doc), "document_schema": d["schema"],
        "producer_key_id": d["signature"]["key_id"], "submitter": "test", "received_at": at,
        "subject": {"repo": s["repo"], "commit": s["head_commit"], "tree_hash": s["tree_hash"]},
        "ledger_checked": checked,
        "not_checked": WORDS.iter().filter(|w| !checked.contains(w)).collect::<Vec<_>>(),
    });
    let differences: Vec<&str> = if outcome == "disagrees" {
        vec!["check ok: submitted passed, re-run failed"]
    } else {
        vec![]
    };
    entry["rerun"] = json!({"outcome": outcome, "reason": format!("attempt {n}: {outcome}"),
        "differences": differences, "finished_at": at, "not_rerun": ["the agent's environment"],
        "of_entry": 0, "started_at": at, "steps": [], "validate": null,
        "vibecheck_sha256": null, "worker_bundle_sha256": null, "worker_key_id": null});
    let mut leaf = vec![0u8];
    leaf.extend(canonical_bytes(&entry).unwrap());
    let head = signed(
        json!({"schema": TREE_HEAD_SCHEMA, "ledger_id": key_id(&k.verifying_key()),
        "size": 1, "root": sha256_hex(&leaf), "issued_at": at}),
    );
    let r = signed(json!({"schema": SCHEMA, "entry": entry,
        "inclusion_proof": {"leaf_index": 0, "tree_size": 1, "hashes": []}, "tree_head": head}));
    let mut b = canonical_bytes(&r).unwrap();
    b.push(b'\n');
    b
}

fn sh(dir: &Path, home: &Path, prog: &Path, args: &[&str]) -> String {
    let out = Command::new(prog)
        .args(args)
        .current_dir(dir)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOME", home)
        .env("GIT_AUTHOR_NAME", "agent")
        .env("GIT_AUTHOR_EMAIL", "agent@example.com")
        .env("GIT_COMMITTER_NAME", "agent")
        .env("GIT_COMMITTER_EMAIL", "agent@example.com")
        .output()
        .unwrap();
    assert!(out.status.success(), "{prog:?} {args:?}: {out:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A repo with one real vibecheck run, whose receipt.json was committed
/// once per re-run attempt in `outcomes`, then exported. Returns the pack.
fn scenario(root: &Path, outcomes: &[&str]) -> PathBuf {
    let vibecheck =
        PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit")).with_file_name("vibecheck");
    assert!(vibecheck.exists(), "build the vibecheck binary first");
    let git = Path::new("git");
    let (app, home) = (root.join("app"), root.join("home"));
    std::fs::create_dir_all(&app).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    sh(&app, &home, git, &["init", "-q", "-b", "main"]);
    sh(&app, &home, &vibecheck, &["init"]);
    std::fs::write(app.join("vibecheck.toml"), "version = 0\n\n[env]\npass = [\"PATH\"]\ncache_dirs = []\n\n[[check]]\nid = \"ok\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\ntimeout_secs = 60\n").unwrap();
    std::fs::write(app.join("a"), "a\n").unwrap();
    sh(&app, &home, git, &["add", "-A"]);
    sh(&app, &home, git, &["commit", "-qm", "base"]);
    let base = sh(&app, &home, git, &["rev-parse", "HEAD"]);
    std::fs::write(app.join("a"), "b\n").unwrap();
    sh(&app, &home, git, &["commit", "-qam", "change"]);
    sh(&app, &home, &vibecheck, &["verify", "--base", &base]);
    let out = app.join(".vibecheck/out");
    let dir = std::fs::read_dir(&out)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let doc = std::fs::read(dir.join("attestation.json")).unwrap();
    for (n, outcome) in outcomes.iter().enumerate() {
        std::fs::write(dir.join("receipt.json"), receipt(&doc, outcome, n + 1)).unwrap();
        sh(&app, &home, git, &["add", "-f", "-A", ".vibecheck"]);
        sh(
            &app,
            &home,
            git,
            &["commit", "-qm", &format!("vibecheck: re-run receipt {n}")],
        );
    }
    let k = signing_key_from_seed(LEDGER_SEED);
    std::fs::write(
        root.join("ledger.pub"),
        encode_public_key(&k.verifying_key()),
    )
    .unwrap();
    std::fs::write(
        root.join("exporter"),
        encode_signing_key(&signing_key_from_seed(EXPORTER_SEED)),
    )
    .unwrap();
    let pack = root.join("pack");
    let audit = PathBuf::from(env!("CARGO_BIN_EXE_vibecheck-audit"));
    let (l, e, p) = (root.join("ledger.pub"), root.join("exporter"), pack.clone());
    sh(
        &app,
        &home,
        &audit,
        &[
            "export",
            "--base",
            &base,
            "--out",
            p.to_str().unwrap(),
            "--key",
            e.to_str().unwrap(),
            "--ledger-key",
            l.to_str().unwrap(),
        ],
    );
    pack
}

fn check(pack: &Path) -> (bool, String) {
    let out = Command::new("python3")
        .arg("-I")
        .arg(pack.join("verify.py"))
        .arg(pack)
        .output()
        .unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

fn holds(pack: &Path, fact: &str) -> bool {
    let s: Value =
        serde_json::from_slice(&std::fs::read(pack.join("summary.json")).unwrap()).unwrap();
    s["facts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|f| f["fact"] == fact && f["holds"] == true)
}

fn read(pack: &Path, name: &str) -> String {
    std::fs::read_to_string(pack.join(name)).unwrap()
}

/// Rebuilds and re-signs the manifest, as a dishonest exporter would.
fn resign(pack: &Path) {
    let key = signing_key_from_seed(EXPORTER_SEED);
    let mut names = Vec::new();
    let mut stack = vec![pack.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p)
            } else {
                names.push(p.strip_prefix(pack).unwrap().to_str().unwrap().to_string())
            }
        }
    }
    names.retain(|n| n != "manifest.json" && n != "manifest.dsse.json");
    names.sort();
    let mut manifest: Value = serde_json::from_str(&read(pack, "manifest.json")).unwrap();
    manifest["subject"] = names.iter().map(|n| json!({"name": n, "digest": {"sha256": sha256_hex(&std::fs::read(pack.join(n)).unwrap())}})).collect();
    let write = |name: &str, v: &Value| {
        let mut b = canonical_bytes(v).unwrap();
        b.push(b'\n');
        std::fs::write(pack.join(name), b).unwrap();
    };
    write("manifest.json", &manifest);
    let payload = canonical_bytes(&manifest).unwrap();
    let t = "application/vnd.in-toto+json";
    let mut pae = format!("DSSEv1 {} {t} {} ", t.len(), payload.len()).into_bytes();
    pae.extend_from_slice(&payload);
    write(
        "manifest.dsse.json",
        &json!({"payload": base64_encode(&payload), "payloadType": t,
        "signatures": [{"keyid": key_id(&key.verifying_key()), "sig": sign(&key, &pae)}]}),
    );
}

fn retried_then_agreed(root: &Path) {
    let pack = scenario(root, &["could_not_run", "could_not_run", "agrees"]);
    let report = read(&pack, "report.md");
    let (ok, text) = check(&pack);
    claim(ok, &format!("the pack does not check out:\n{text}"));
    claim(
        report.contains("after 2 earlier re-runs that could not run) a ledger whose key you pinned re-ran itself and agreed"),
        &format!("the report does not say the run agreed after 2 failed attempts:\n{report}"),
    );
    claim(
        holds(&pack, "independently_re_run"),
        "an earlier could-not-run hides the later agreement",
    );
    let commits: Value = serde_json::from_str(&read(&pack, "commits.json")).unwrap();
    let a = &commits["accepted"][0];
    claim(
        a["failed_rerun_attempts"] == 2 && a["rerun"]["outcome"] == "agrees",
        &format!("commits.json does not carry the agreement and 2 failed attempts: {a}"),
    );
    let attempts = pack.join(format!(
        "evidence/{}/attempts",
        a["bundle"].as_str().unwrap()
    ));
    claim(
        std::fs::read_dir(&attempts).map(|d| d.count()).unwrap_or(0) == 2,
        "the earlier attempts are not in the pack",
    );
    // A pack that hides the failed attempts is refused, even re-signed.
    let mut commits = commits;
    commits["accepted"][0]["failed_rerun_attempts"] = json!(0);
    let mut b = canonical_bytes(&commits).unwrap();
    b.push(b'\n');
    std::fs::write(pack.join("commits.json"), b).unwrap();
    resign(&pack);
    let (ok, text) = check(&pack);
    claim(
        !ok && text.contains("failed re-run attempts"),
        &format!("a pack hiding failed attempts was accepted:\n{text}"),
    );
}

fn retried_then_disagreed(root: &Path) {
    let pack = scenario(root, &["could_not_run", "disagrees"]);
    let report = read(&pack, "report.md");
    let (ok, text) = check(&pack);
    claim(ok, &format!("the pack does not check out:\n{text}"));
    claim(
        report.contains("after 1 earlier re-run that could not run) a pinned ledger re-ran and got a different result"),
        &format!("the report does not count the later disagreement:\n{report}"),
    );
    claim(
        read(&pack, "commits.json").contains("\"status\":\"failed\""),
        "a disagreeing re-run is not counted as failed",
    );
    claim(
        !holds(&pack, "independently_re_run"),
        "a disagreeing re-run counts as re-run",
    );
}

#[test]
fn the_later_rerun_decides_and_earlier_attempts_show() {
    let root =
        std::env::temp_dir().join(format!("vibecheck-rerun-attempts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    retried_then_agreed(&root.join("agreed"));
    retried_then_disagreed(&root.join("disagreed"));
    let _ = std::fs::remove_dir_all(&root);
}
