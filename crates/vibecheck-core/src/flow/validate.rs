//! `vibecheck validate`: check a bundle on any machine that has the repo.

use std::path::{Path, PathBuf};

use crate::bundle::{Attestation, Verdict, BUNDLE_FILE};
use crate::digest::sha256_hex;
use crate::flow::show::{not_proven, signer_line};
use crate::flow::{absolute, internal, load_trust, stopped, Exit, Stop, EXIT_FAIL, EXIT_PASS};
use crate::keys::Signer;
use crate::limits::{MAX_BUNDLE_BYTES, MAX_LOG_READ_BYTES};
use crate::traits::World;
use crate::validate::check_bundle;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidateArgs {
    /// `attestation.json` or the directory holding it.
    pub bundle: PathBuf,
    /// The commit whose tree the bundle must attest.
    pub commit: String,
    pub trusted_key_files: Vec<PathBuf>,
}

pub fn run(w: &World, args: &ValidateArgs) -> Exit {
    match validate(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

/// Exits 0 only for an authentic bundle that says pass for this commit's tree.
fn validate(w: &World, args: &ValidateArgs) -> Result<Exit, Stop> {
    let cwd = w.fs.current_dir().map_err(internal)?;
    let file = bundle_file(w, &absolute(&cwd, &args.bundle)?)?;
    let dir = file
        .parent()
        .ok_or_else(|| Stop::Usage("bad bundle path".into()))?
        .to_path_buf();
    let trust = load_trust(w, &args.trusted_key_files)?;
    let bytes = match w.fs.read(&file, MAX_BUNDLE_BYTES) {
        Ok(b) => b,
        Err(e) => return Ok(reject(&format!("cannot read {}: {e}", file.display()))),
    };
    let bundle = match check_bundle(&bytes, &trust) {
        Ok(b) => b,
        Err(e) => return Ok(reject(&e)),
    };
    if let Err(e) = check_logs(w, &dir, &bundle) {
        return Ok(reject(&e));
    }
    if let Err(e) = check_tree(w, &cwd, &args.commit, &bundle) {
        return Ok(reject(&e));
    }
    Ok(accepted(
        &bundle,
        &args.commit,
        trust.signer(&bundle.signature.key_id),
    ))
}

/// Only a file named `attestation.json` is a bundle. verify writes it under
/// another name until it is published, so a crash mid-publish leaves nothing
/// validate accepts (invariant 3).
fn bundle_file(w: &World, path: &Path) -> Result<PathBuf, Stop> {
    let inside = path.join(BUNDLE_FILE);
    if w.fs.exists(&inside).map_err(internal)? {
        return Ok(inside);
    }
    if path.file_name().and_then(|n| n.to_str()) != Some(BUNDLE_FILE) {
        return Err(Stop::Usage(format!(
            "{} is not {BUNDLE_FILE} or a directory holding one",
            path.display()
        )));
    }
    Ok(path.to_path_buf())
}

/// Invariant 2: every log hash in the bundle matches the log on disk.
fn check_logs(w: &World, dir: &Path, bundle: &Attestation) -> Result<(), String> {
    for step in bundle.all_steps() {
        let path = dir.join(&step.log_path);
        let log =
            w.fs.read(&path, MAX_LOG_READ_BYTES)
                .map_err(|e| format!("log {}: {e}", step.log_path))?;
        if sha256_hex(&log) != step.log_sha256 {
            return Err(format!(
                "log {} does not match its hash in the bundle",
                step.log_path
            ));
        }
    }
    Ok(())
}

fn check_tree(w: &World, cwd: &Path, commit: &str, bundle: &Attestation) -> Result<(), String> {
    let repo = w.git.repo_root(cwd)?;
    let resolved = w
        .git
        .resolve_commit(&repo, commit)?
        .ok_or_else(|| format!("{commit:?} does not name a commit here"))?;
    let tree = w.git.tree_of(&repo, &resolved)?;
    if tree != bundle.subject.tree_hash {
        return Err(format!(
            "bundle attests tree {} but {commit} ({resolved}) has tree {tree}",
            bundle.subject.tree_hash
        ));
    }
    Ok(())
}

fn reject(reason: &str) -> Exit {
    Exit {
        code: EXIT_FAIL,
        stdout: format!("INVALID: {reason}\n"),
    }
}

fn accepted(bundle: &Attestation, commit: &str, signer: Signer) -> Exit {
    let mut out = String::new();
    let checked = [
        "schema and canonical form",
        "signature checked against the public key in the bundle",
        "result recomputed from the recorded checks",
        "every log matches its hash",
    ];
    for c in checked {
        out.push_str(&format!("ok: {c}\n"));
    }
    out.push_str(&format!(
        "ok: tree {} matches {commit}\n",
        bundle.subject.tree_hash
    ));
    out.push_str(&signer_line(&bundle.signature.key_id, signer));
    out.push_str(&not_proven(bundle));
    if bundle.result == Verdict::Fail {
        out.push_str(
            "FAILED: an authentic record of a run whose checks failed; nothing in it was \
             altered\n",
        );
        return Exit {
            code: EXIT_FAIL,
            stdout: out,
        };
    }
    out.push_str("VALID: pass\n");
    Exit {
        code: EXIT_PASS,
        stdout: out,
    }
}
