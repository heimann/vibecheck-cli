//! Pure validation of `attestation.json` bytes.
//!
//! A bundle is accepted only if the signature covers exactly the bytes that
//! were parsed: the file must be in canonical form, every field must be known,
//! and the parsed struct must serialize back to the same JSON value.

use serde_json::Value;

use crate::bundle::{
    compute_verdict, signing_bytes, Attestation, ClaimsRecord, KeptRecord, StepRecord, Verdict,
    BUNDLE_FILE, SCHEMA, SCHEMA_V0, SIGNATURE_ALG,
};
use crate::claims::{
    after_log_path, base_setup_id, base_setup_log_path, before_log_path, is_plain_path,
    old_test_log_path, origin_before_log_path, origin_setup_id, origin_setup_log_path,
};
use crate::config::{check_id, check_log_path, runs_for, setup_id, setup_log_path};
use crate::digest::{is_git_oid, is_lower_hex};
use crate::keys::{decode_public_key, encode_public_key, verify, Signer, Trust};
use crate::limits::MAX_BUNDLE_BYTES;
use crate::limits::{
    MAX_CLAIMS, MAX_DEPENDS_ON, MAX_FAILS_WITH_BYTES, MAX_PATH_BYTES, MAX_REASON_BYTES,
    MAX_SAYS_BYTES, MAX_TOUCHED_LISTED,
};

/// Checks everything that can be checked from the bundle bytes alone.
/// Logs and the tree hash are checked by the caller against the outside world.
pub fn check_bundle(bytes: &[u8], trust: &Trust) -> Result<Attestation, String> {
    let bundle = check_authentic(bytes, trust)?;
    check_attests(&bundle)?;
    Ok(bundle)
}

/// Written by vibecheck with a key `trust` accepts and unedited since, with a result
/// that follows from its steps; it may still attest nothing (dirty, or a
/// step changed the tree), which `check_bundle` also rejects.
pub fn check_authentic(bytes: &[u8], trust: &Trust) -> Result<Attestation, String> {
    let (value, bundle) = parse_strict(bytes)?;
    check_fields(&bundle)?;
    check_signature(&value, &bundle, trust)?;
    check_result(&bundle)?;
    Ok(bundle)
}

/// Parses without checking the signature, for `show`. Still rejects anything
/// that is not exactly what vibecheck writes.
pub fn parse_strict(bytes: &[u8]) -> Result<(Value, Attestation), String> {
    if bytes.len() as u64 > MAX_BUNDLE_BYTES {
        return Err(format!(
            "{BUNDLE_FILE} is larger than {MAX_BUNDLE_BYTES} bytes"
        ));
    }
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("{BUNDLE_FILE} is not JSON: {e}"))?;
    if value["signature"].is_object() && value["signature"].get("public_key").is_none() {
        return Err(format!(
            "{BUNDLE_FILE} was made by an older vibecheck (no signature.public_key); re-run verify"
        ));
    }
    // The optional session block is checked by `check_signature`.
    let mut fields = value.clone();
    if let Some(o) = fields.as_object_mut() {
        o.remove("session");
    }
    let bundle: Attestation = serde_json::from_value(fields.clone())
        .map_err(|e| format!("{BUNDLE_FILE} does not match schema {SCHEMA}: {e}"))?;
    let reserialized = serde_json::to_value(&bundle).map_err(|e| e.to_string())?;
    if reserialized != fields {
        return Err(format!("{BUNDLE_FILE} has fields that do not round-trip"));
    }
    let mut canonical = crate::bundle::canonical_bytes(&value)?;
    canonical.push(b'\n');
    if canonical != bytes {
        return Err(format!(
            "{BUNDLE_FILE} is not in canonical form, so it was edited after signing"
        ));
    }
    Ok((value, bundle))
}

fn check_fields(b: &Attestation) -> Result<(), String> {
    match (b.schema.as_str(), &b.claims) {
        (SCHEMA, Some(p)) => check_promises(p)?,
        (SCHEMA_V0, None) => {}
        _ => {
            return Err(format!(
                "schema is {:?}, expected {SCHEMA:?} with promises or {SCHEMA_V0:?} without",
                b.schema
            ))
        }
    }
    let s = &b.subject;
    for (name, oid) in [
        ("head_commit", &s.head_commit),
        ("tree_hash", &s.tree_hash),
        ("base_commit", &s.base_commit),
    ] {
        if !is_git_oid(oid) {
            return Err(format!("subject.{name} is not a git object id"));
        }
    }
    if !is_lower_hex(&b.environment.config_sha256, 64) {
        return Err("environment.config_sha256 is not a SHA-256 hex digest".into());
    }
    let bad_tools = |tools: &std::collections::BTreeMap<String, String>| {
        tools.len() > crate::limits::MAX_TOOLS
            || tools.iter().any(|(name, version)| {
                name.is_empty()
                    || name.len() > crate::limits::MAX_ID_BYTES
                    || !name
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
                    || version.is_empty()
                    || version.len() > crate::limits::MAX_TOOL_VERSION_BYTES
                    || version.chars().any(char::is_control)
            })
    };
    crate::flow::global_settings::check_names(&b.environment.global_settings_changed)?;
    if bad_tools(&b.environment.tools) || bad_tools(&b.environment.tools_from_own_path) {
        return Err("environment.tools is not a short list of tool names and version lines".into());
    }
    if b.change.files_changed != b.change.paths.len() as u64 {
        return Err("change.files_changed does not match change.paths".into());
    }
    if b.checks.is_empty() {
        return Err("bundle records no checks".into());
    }
    for (i, step) in b.setup.iter().enumerate() {
        check_step(step, &setup_id(i), &setup_log_path(i))?;
        if !step.required || step.kind != "setup" {
            return Err(format!(
                "{}: setup steps must be required and of kind setup",
                step.id
            ));
        }
    }
    for (i, step) in b.checks.iter().enumerate() {
        check_id(&step.id)?;
        check_step(step, &step.id, &check_log_path(&step.id))?;
        if b.checks[..i].iter().any(|o| o.id == step.id) {
            return Err(format!("check id {} appears twice", step.id));
        }
    }
    if !b.checks.iter().any(|c| c.required) {
        return Err("bundle records no required check that ran".into());
    }
    check_skipped(b)
}

/// A skip is by the rule only if vibecheck.toml did not change and no
/// changed path matches the check's patterns; anything else could hide a
/// check that should have run.
fn check_skipped(b: &Attestation) -> Result<(), String> {
    if !b.skipped.is_empty() && b.change.config_changed {
        return Err("checks were skipped although vibecheck.toml changed".into());
    }
    for (i, s) in b.skipped.iter().enumerate() {
        check_id(&s.id)?;
        let twice =
            b.checks.iter().any(|c| c.id == s.id) || b.skipped[..i].iter().any(|o| o.id == s.id);
        if twice {
            return Err(format!("check id {} appears twice", s.id));
        }
        let patterns_ok = !s.when_changed.is_empty()
            && s.when_changed.len() <= MAX_DEPENDS_ON
            && s.when_changed
                .iter()
                .all(|w| w != "**" && is_plain_path(w, true));
        if !patterns_ok {
            return Err(format!("{}: skipped with invalid when_changed", s.id));
        }
        if runs_for(&s.when_changed, &b.change.paths) {
            return Err(format!(
                "{}: skipped although a changed path matches its when_changed",
                s.id
            ));
        }
    }
    Ok(())
}

fn check_kept(k: &KeptRecord) -> Result<(), String> {
    check_id(&k.id)?;
    check_says(&k.id, &k.says)?;
    check_hashes(&k.id, &k.claim_sha256, &k.deps_sha256)?;
    check_step(&k.after, &k.id, &after_log_path(&k.id))?;
    if let Some(old) = &k.old_test {
        check_step(old, &k.id, &old_test_log_path(&k.id))?;
    }
    if let Some(r) = &k.rerun {
        if r.fails_with.is_empty() || r.fails_with.len() > MAX_FAILS_WITH_BYTES {
            return Err(format!("claim {}: bad fails_with", k.id));
        }
        if k.old_test.is_none() {
            return Err(format!(
                "claim {}: an old-code run without an edited test",
                k.id
            ));
        }
        // An edited test runs on the base when the change touched the
        // claim's code, and on its origin when it did not.
        match &r.origin {
            None if k.touched_count == 0 => {
                return Err(format!(
                    "claim {}: a base run of a test whose code the change did not touch",
                    k.id
                ))
            }
            None => check_step(&r.before, &k.id, &before_log_path(&k.id))?,
            Some(_) if k.touched_count > 0 => {
                return Err(format!(
                    "claim {}: an origin run although the change touched the claim's code",
                    k.id
                ))
            }
            Some(o) => {
                if !is_git_oid(&o.commit) {
                    return Err(format!("claim {}: origin is not a git object id", k.id));
                }
                for (i, step) in o.setup.iter().enumerate() {
                    check_step(
                        step,
                        &origin_setup_id(i),
                        &origin_setup_log_path(&o.commit, i),
                    )?;
                }
                check_step(&r.before, &k.id, &origin_before_log_path(&k.id))?;
            }
        }
    }
    if k.touched.len() > MAX_TOUCHED_LISTED
        || (k.touched.len() as u64) > k.touched_count
        || (k.touched.len() < MAX_TOUCHED_LISTED && k.touched.len() as u64 != k.touched_count)
        || k.touched
            .iter()
            .any(|p| p.is_empty() || p.len() > MAX_PATH_BYTES)
    {
        return Err(format!("claim {}: bad touched files", k.id));
    }
    Ok(())
}

fn check_promises(p: &ClaimsRecord) -> Result<(), String> {
    for h in [&p.file_sha256, &p.base_file_sha256].into_iter().flatten() {
        if !is_lower_hex(h, 64) {
            return Err("claims: a file hash is not a SHA-256 hex digest".into());
        }
    }
    if p.set_up != (p.file_sha256.is_some() || p.base_file_sha256.is_some()) {
        return Err("claims.set_up does not match the recorded files".into());
    }
    if p.reason
        .as_ref()
        .is_some_and(|r| r.is_empty() || r.len() > MAX_REASON_BYTES)
    {
        return Err("claims.reason is empty or too long".into());
    }
    if p.new.len() + p.kept.len() + p.removed.len() > 2 * MAX_CLAIMS {
        return Err("claims: too many promises".into());
    }
    let base_rerun = |k: &KeptRecord| k.rerun.as_ref().is_some_and(|r| r.origin.is_none());
    if p.new.is_empty() && !p.kept.iter().any(base_rerun) && !p.base_setup.is_empty() {
        return Err("claims: base setup recorded with no claim run on the base".into());
    }
    for (i, step) in p.base_setup.iter().enumerate() {
        check_step(step, &base_setup_id(i), &base_setup_log_path(i))?;
    }
    let mut ids: Vec<&str> = Vec::new();
    for n in &p.new {
        check_id(&n.id)?;
        check_says(&n.id, &n.says)?;
        if n.fails_with.is_empty() || n.fails_with.len() > MAX_FAILS_WITH_BYTES {
            return Err(format!("promise {}: bad fails_with", n.id));
        }
        check_hashes(&n.id, &n.claim_sha256, &n.deps_sha256)?;
        check_step(&n.before, &n.id, &before_log_path(&n.id))?;
        check_step(&n.after, &n.id, &after_log_path(&n.id))?;
        ids.push(&n.id);
    }
    for k in &p.kept {
        check_kept(k)?;
        ids.push(&k.id);
    }
    for r in &p.removed {
        check_id(&r.id)?;
        ids.push(&r.id);
    }
    check_untested(p)?;
    ids.extend(p.untested.iter().map(|u| u.id.as_str()));
    for (i, id) in ids.iter().enumerate() {
        if ids[..i].contains(id) {
            return Err(format!("promise id {id} appears twice"));
        }
    }
    Ok(())
}

/// Untested claims are recorded only to be flagged, but stay bounded.
fn check_untested(p: &ClaimsRecord) -> Result<(), String> {
    if p.untested.len() > MAX_CLAIMS {
        return Err("claims: too many untested claims".into());
    }
    for u in &p.untested {
        check_id(&u.id)?;
        check_says(&u.id, &u.says)?;
        if !is_lower_hex(&u.claim_sha256, 64)
            || u.changes.is_empty()
            || u.changes.len() > MAX_DEPENDS_ON
            || u.changes
                .iter()
                .any(|c| c.is_empty() || c.len() > 2 * MAX_SAYS_BYTES)
        {
            return Err(format!("claim {}: bad untested record", u.id));
        }
    }
    Ok(())
}

fn check_hashes(id: &str, claim: &str, deps: &str) -> Result<(), String> {
    if !is_lower_hex(claim, 64) || !is_lower_hex(deps, 64) {
        return Err(format!(
            "claim {id}: claim_sha256 or deps_sha256 is not a SHA-256 hex digest"
        ));
    }
    Ok(())
}

fn check_says(id: &str, says: &str) -> Result<(), String> {
    if says.is_empty() || says.len() > MAX_SAYS_BYTES {
        return Err(format!("promise {id}: says is empty or too long"));
    }
    Ok(())
}

/// Log paths must be the ones vibecheck derives from the step id, so a bundle
/// cannot point validate at a file outside its own `logs/` directory.
fn check_step(step: &StepRecord, id: &str, log_path: &str) -> Result<(), String> {
    if step.id != id || step.log_path != log_path {
        return Err(format!(
            "step {:?} has an unexpected id or log path",
            step.id
        ));
    }
    if !is_lower_hex(&step.log_sha256, 64) {
        return Err(format!(
            "{}: log_sha256 is not a SHA-256 hex digest",
            step.id
        ));
    }
    if step.exit_code.is_some() && step.signal.is_some() {
        return Err(format!("{}: has both an exit code and a signal", step.id));
    }
    Ok(())
}

/// The signature is checked against the public key the bundle carries,
/// which must be exactly what vibecheck writes and match `key_id`. In strict
/// mode the signer must also be listed or this machine's own key.
fn check_signature(value: &Value, b: &Attestation, trust: &Trust) -> Result<(), String> {
    let s = &b.signature;
    if s.alg != SIGNATURE_ALG {
        return Err(format!(
            "signature.alg is {:?}, expected {SIGNATURE_ALG:?}",
            s.alg
        ));
    }
    let key = decode_public_key(&s.public_key).map_err(|e| format!("signature.public_key: {e}"))?;
    if encode_public_key(&key.key).trim_end() != s.public_key {
        return Err("signature.public_key is not in canonical base64".into());
    }
    if key.key_id != s.key_id {
        return Err("signature.key_id is not the SHA-256 of signature.public_key".into());
    }
    if trust.strict() && trust.signer(&s.key_id) == Signer::Unvouched {
        return Err(format!(
            "signed by key {}, which is not in your trusted keys (a trusted_keys file or \
             --trusted-key turns on strict mode)",
            s.key_id
        ));
    }
    let message = signing_bytes(value)?;
    verify(&key.key, &message, &s.sig)?;
    // A session block must check out too; who it names is not trusted here.
    crate::session::check_block(value, &s.key_id)?;
    Ok(())
}

/// The recorded result must be what the proved computation gives for the
/// recorded steps.
fn check_result(b: &Attestation) -> Result<(), String> {
    let (computed, evidence) = compute_verdict(
        &b.setup,
        &b.checks,
        b.environment.clean_worktree,
        b.claims.as_ref(),
    );
    if let Some(p) = &b.claims {
        if p.evidence != evidence {
            return Err("claims.evidence is not what the recorded promise runs give".into());
        }
    }
    if computed != b.result {
        return Err(format!(
            "result says {} but the recorded checks give {}",
            b.result.as_str(),
            computed.as_str()
        ));
    }
    assert!(b.result != Verdict::Pass || computed == Verdict::Pass);
    Ok(())
}

/// An attested run must have been clean.
fn check_attests(b: &Attestation) -> Result<(), String> {
    if b.environment.dirty {
        return Err(
            "bundle was made with uncommitted changes (dirty), so it attests nothing".into(),
        );
    }
    if !b.environment.clean_worktree {
        return Err(
            "a step changed tracked files in the worktree, so later steps did not run on this tree"
                .into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn bundle(paths: &[&str], config_changed: bool) -> Attestation {
        let step = json!({
            "id": "ok", "kind": "test", "command": "true", "required": true,
            "exit_code": 0, "signal": null, "timed_out": false, "log_limit_exceeded": false,
            "duration_ms": 1, "log_path": "logs/ok.log", "log_sha256": "e".repeat(64),
        });
        let v = json!({
            "schema": SCHEMA,
            "subject": { "repo": "", "head_commit": "a".repeat(40), "tree_hash": "b".repeat(40),
                         "base_commit": "c".repeat(40) },
            "change": { "files_changed": paths.len(), "insertions": 0, "deletions": 0,
                        "paths": paths, "config_changed": config_changed },
            "environment": { "clean_worktree": true, "dirty": false, "platform": "t",
                             "vibecheck_version": "0", "env_passed": [], "caches_shared": [],
                             "config_sha256": "d".repeat(64) },
            "agent": { "session": null },
            "setup": [],
            "checks": [step],
            "skipped": [{ "id": "ui", "kind": "test", "command": "exit 1", "required": true,
                          "when_changed": ["ui/**"] }],
            "result": "pass",
            "started_at": "2026-11-29T00:00:00Z",
            "finished_at": "2026-11-29T00:00:01Z",
            "signature": { "alg": "ed25519", "key_id": "", "public_key": "", "sig": "" },
        });
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn a_skip_must_be_by_the_rule() {
        assert_eq!(check_skipped(&bundle(&["a.txt", "uix/b"], false)), Ok(()));
        let hidden = check_skipped(&bundle(&["a.txt", "ui/row.html"], false));
        assert!(hidden.unwrap_err().contains("a changed path matches"));
        let config = check_skipped(&bundle(&["vibecheck.toml"], true));
        assert!(config.unwrap_err().contains("vibecheck.toml changed"));
        let mut twice = bundle(&["a.txt"], false);
        twice.skipped[0].id = "ok".into();
        assert!(check_skipped(&twice).unwrap_err().contains("twice"));
    }
}
