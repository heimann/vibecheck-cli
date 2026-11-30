//! `vibecheck evidence retire <record> --reason "<why>"`: move a committed
//! record from `.vibecheck/evidence/<id>/<sha>/` to
//! `.vibecheck/retired/<id>/<sha>/`, with the reason beside it, and commit
//! that. Nothing counts a retired record as holding; one that says broken
//! still counts as broken, so retiring never clears a broken claim. Every
//! retirement is flagged for a person, loudly when the record says broken
//! or cannot be checked. The files move unchanged: a record edited in the
//! worktree is refused.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use crate::claims::parse_ls_tree;
use crate::config::check_id;
use crate::evidence::{check, Outcome, RECORD_FILE, RETIRED_DIR, RETIRED_FILE};
use crate::flow::evidence_add::read_raw;
use crate::flow::records::EVIDENCE_DIR;
use crate::flow::submit::load_ledger_keys;
use crate::flow::{absolute, internal, stopped, Exit, Stop, EXIT_FAIL, EXIT_PASS};
use crate::limits::{MAX_LOGS_PER_RECORD, MAX_LOG_READ_BYTES, MAX_REASON_BYTES};
use crate::traits::World;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetireArgs {
    /// The record's directory, `.vibecheck/evidence/<id>/<sha>`.
    pub record: PathBuf,
    /// Why, in one line; stored as `retired.txt`.
    pub reason: String,
}

pub fn run(w: &World, args: &RetireArgs) -> Exit {
    match retire(w, args) {
        Ok(exit) => exit,
        Err(stop) => stopped(w, &stop),
    }
}

fn retire(w: &World, args: &RetireArgs) -> Result<Exit, Stop> {
    let reason = args.reason.trim();
    if reason.is_empty() || reason.len() > MAX_REASON_BYTES || reason.contains('\n') {
        return Err(Stop::Usage(format!(
            "evidence retire: --reason takes one line of at most {MAX_REASON_BYTES} bytes"
        )));
    }
    let cwd = w.fs.current_dir().map_err(internal)?;
    let repo = w.git.repo_root(&cwd).map_err(Stop::Usage)?;
    let path = absolute(&cwd, &args.record)?;
    let path = if path.ends_with(RECORD_FILE) {
        path.parent().map(Path::to_path_buf).unwrap_or(path)
    } else {
        path
    };
    let rel = record_rel(&repo, &path)?;
    let moved_rel = format!("{RETIRED_DIR}{}", &rel[EVIDENCE_DIR.len()..]);
    let moved = repo.join(&moved_rel);
    let head = w
        .git
        .resolve_commit(&repo, "HEAD")
        .map_err(internal)?
        .ok_or_else(|| Stop::Usage("the repo has no commits".into()))?;
    let tracked = tracked_files(w, &repo, &head, &rel)?;
    if !tracked.contains(RECORD_FILE) {
        return Ok(refuse(&format!("{rel} is not a record committed at HEAD")));
    }
    if w.fs.exists(&moved).map_err(internal)? {
        return Ok(refuse(&format!("{moved_rel} already exists")));
    }
    if let Err(e) = unchanged(w, &repo, &head, &rel, &tracked) {
        return Ok(refuse(&e));
    }
    let says = what_it_says(w, &path)?;
    let parent = moved
        .parent()
        .ok_or_else(|| internal("bad retired path".into()))?;
    w.fs.create_dir_all(parent).map_err(internal)?;
    w.fs.rename(&path, &moved).map_err(internal)?;
    w.fs.write_atomic(
        &moved.join(RETIRED_FILE),
        format!("{reason}\n").as_bytes(),
        false,
    )
    .map_err(internal)?;
    let message = format!("vibecheck: retire evidence {rel}");
    w.git
        .commit_proof(&repo, &[path, moved], &message)
        .map_err(internal)?;
    Ok(Exit {
        code: EXIT_PASS,
        stdout: retired_text(&rel, &moved_rel, reason, &says),
    })
}

/// The record directory's path from the repo root, refused unless it is
/// exactly `.vibecheck/evidence/<id>/<sha>`.
fn record_rel(repo: &Path, path: &Path) -> Result<String, Stop> {
    let rel = path
        .strip_prefix(repo)
        .ok()
        .and_then(Path::to_str)
        .ok_or_else(|| Stop::Usage(format!("{} is not inside the repo", path.display())))?;
    let rest = rel
        .strip_prefix(EVIDENCE_DIR)
        .and_then(|r| r.strip_prefix('/'))
        .unwrap_or_default();
    let parts: Vec<&str> = rest.split('/').collect();
    let ok = match parts.as_slice() {
        [id, sha] => {
            check_id(id).is_ok() && sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit())
        }
        _ => false,
    };
    if !ok {
        return Err(Stop::Usage(format!(
            "evidence retire: give a record directory, {EVIDENCE_DIR}/<claim>/<sha256>; got {rel:?}"
        )));
    }
    Ok(rel.to_string())
}

/// The record's files committed at HEAD, as paths inside its directory.
fn tracked_files(w: &World, repo: &Path, head: &str, rel: &str) -> Result<BTreeSet<String>, Stop> {
    let tree = parse_ls_tree(&w.git.ls_tree(repo, head).map_err(internal)?).map_err(internal)?;
    let prefix = format!("{rel}/");
    let files: BTreeSet<String> = tree
        .iter()
        .filter_map(|e| e.path.strip_prefix(&prefix).map(str::to_string))
        .collect();
    if files.len() > MAX_LOGS_PER_RECORD + 2 {
        return Err(Stop::Usage(format!(
            "{rel} has more files than a record has"
        )));
    }
    Ok(files)
}

/// Every file is as committed, and nothing else is in the directory, so
/// the retired copy is exactly the record that was live.
fn unchanged(
    w: &World,
    repo: &Path,
    head: &str,
    rel: &str,
    tracked: &BTreeSet<String>,
) -> Result<(), String> {
    for f in tracked {
        let at = format!("{rel}/{f}");
        let committed = w.git.read_file_at(repo, head, &at, MAX_LOG_READ_BYTES)?;
        let here = w.fs.read(&repo.join(&at), MAX_LOG_READ_BYTES).ok();
        if committed.is_none() || here != committed {
            return Err(format!(
                "{at} differs from HEAD; commit or restore it first"
            ));
        }
    }
    let mut dirs: BTreeSet<String> = BTreeSet::from([String::new()]);
    for f in tracked {
        let mut acc = String::new();
        for part in f.split('/').take(f.split('/').count() - 1) {
            acc.push_str(part);
            acc.push('/');
            dirs.insert(acc.clone());
        }
    }
    for d in &dirs {
        let names =
            w.fs.list_dir(&repo.join(rel).join(d), MAX_LOGS_PER_RECORD + 2)?;
        for n in names {
            let p = format!("{d}{n}");
            if !tracked.contains(&p) && !dirs.contains(&format!("{p}/")) {
                return Err(format!("{rel}/{p} is not part of the committed record"));
            }
        }
    }
    Ok(())
}

/// What the record says, by the shared checker with the pinned ledger
/// keys, or why it cannot be checked.
fn what_it_says(w: &World, dir: &Path) -> Result<Result<Outcome, String>, Stop> {
    let ledger = load_ledger_keys(w, &[])?;
    let file = dir.join(RECORD_FILE);
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    Ok(
        read_raw(w, &file, dir).and_then(|raw| match check(&raw, &ledger) {
            Ok(v) if v.record_sha256 == name => Ok(v.outcome),
            Ok(_) => Err("its directory is not named after its hash".to_string()),
            Err(e) => Err(e),
        }),
    )
}

fn retired_text(rel: &str, moved: &str, reason: &str, says: &Result<Outcome, String>) -> String {
    let mut out = format!("retired {rel}\nmoved to {moved}, with the reason \"{reason}\"\n");
    out.push_str(&match says {
        Ok(Outcome::Broken) => "LOUD: it says broken, and it still counts as broken until the \
                                code its claim depends on changes\n"
            .to_string(),
        Ok(o) => format!("it said {}; it no longer counts\n", o.as_str()),
        Err(why) => format!(
            "LOUD: it cannot be checked ({why}), so it might have said broken; nothing reads \
             it now\n"
        ),
    });
    out.push_str(
        "flagged for a person: vibecheck claims lists this retirement, and the gate holds it \
         for the owner's approval when its policy holds removals\n",
    );
    out
}

fn refuse(why: &str) -> Exit {
    Exit {
        code: EXIT_FAIL,
        stdout: format!("refused, nothing retired: {why}\n"),
    }
}
