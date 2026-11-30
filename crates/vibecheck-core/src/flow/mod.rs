//! The commands, written against the four traits only.

pub mod claim_view;
pub mod confirm;
pub mod evidence;
pub mod evidence_add;
pub mod evidence_retire;
pub mod global_settings;
pub mod http;
pub mod init;
pub mod login;
pub mod lookup;
pub mod records;
pub mod results;
pub mod runs;
pub mod show;
pub mod submit;
pub mod validate;
pub mod verify;

use std::path::{Component, Path, PathBuf};

use crate::digest::hex;
use ed25519_dalek::SigningKey;

use crate::keys::{
    decode_public_key, decode_signing_key, encode_public_key, encode_signing_key,
    parse_trusted_keys, signing_key_from_seed, Trust, PUBLIC_KEY_FILE, SIGNING_KEY_FILE,
    TRUSTED_KEYS_FILE,
};
use crate::limits::MAX_KEY_FILE_BYTES;
use crate::traits::{CommitInfo, World};

pub const EXIT_PASS: i32 = 0;
pub const EXIT_FAIL: i32 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_DIRTY: i32 = 3;
/// Not in the spec: the environment broke (disk, git, worktree). No bundle.
pub const EXIT_INTERNAL: i32 = 4;
/// Not in the spec: interrupted before the bundle was published. No bundle.
pub const EXIT_INTERRUPTED: i32 = 130;

/// What a command returns to the shell: an exit code and text for stdout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exit {
    pub code: i32,
    pub stdout: String,
}

/// Why a command stopped early. Each maps to one exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    Usage(String),
    Dirty(String),
    Internal(String),
    Interrupted,
}

impl Stop {
    pub fn code(&self) -> i32 {
        match self {
            Stop::Usage(_) => EXIT_USAGE,
            Stop::Dirty(_) => EXIT_DIRTY,
            Stop::Internal(_) => EXIT_INTERNAL,
            Stop::Interrupted => EXIT_INTERRUPTED,
        }
    }

    pub fn message(&self) -> &str {
        match self {
            Stop::Usage(m) | Stop::Dirty(m) | Stop::Internal(m) => m,
            Stop::Interrupted => "interrupted; no bundle was written",
        }
    }
}

pub fn internal(e: String) -> Stop {
    Stop::Internal(e)
}

/// How far back from a commit `change_of` looks past vibecheck's own commits.
const MAX_OWN_COMMITS: usize = 50;

/// The person's change at `rev` and vibecheck's own commits on top of it,
/// newest first, ending with the change. A commit counts as vibecheck's own
/// when, against its first parent, it changes nothing outside `.vibecheck/`
/// (a run's record, the team server's signatures, a review), whatever its
/// subject says; the first one that changes anything else is the change. A
/// root commit is a change.
pub fn change_of(w: &World, repo: &Path, rev: &str) -> Result<Vec<CommitInfo>, String> {
    let log = w.git.log_first_parent(repo, rev, None, MAX_OWN_COMMITS)?;
    let mut out = Vec::new();
    for (i, c) in log.iter().enumerate() {
        out.push(c.clone());
        let own = match log.get(i + 1) {
            Some(parent) => w.git.diff_numstat(repo, &parent.id, &c.id)?.is_empty(),
            None => false,
        };
        if !own {
            return Ok(out);
        }
    }
    Err(format!(
        "more than {MAX_OWN_COMMITS} of vibecheck's own commits on top of {rev}"
    ))
}

/// A change as people name it: its short id and its subject.
pub fn change_name(c: &CommitInfo) -> String {
    format!("{} \"{}\"", c.id.get(..7).unwrap_or(&c.id), c.subject)
}

/// Reports a stop on stderr and turns it into an exit with no stdout.
pub fn stopped(w: &World, stop: &Stop) -> Exit {
    w.proc
        .stderr_line(&format!("vibecheck: {}", stop.message()));
    Exit {
        code: stop.code(),
        stdout: String::new(),
    }
}

/// `$XDG_CONFIG_HOME/vibecheck`, else `$HOME/.config/vibecheck`.
pub fn config_dir(w: &World) -> Result<PathBuf, Stop> {
    xdg_dir(w, "XDG_CONFIG_HOME", ".config")
}

/// `$XDG_CACHE_HOME/vibecheck`, else `$HOME/.cache/vibecheck`.
pub fn cache_dir(w: &World) -> Result<PathBuf, Stop> {
    xdg_dir(w, "XDG_CACHE_HOME", ".cache")
}

fn xdg_dir(w: &World, var: &str, fallback: &str) -> Result<PathBuf, Stop> {
    if let Some(dir) = w.proc.env_var(var).filter(|d| Path::new(d).is_absolute()) {
        return Ok(Path::new(&dir).join("vibecheck"));
    }
    match w
        .proc
        .env_var("HOME")
        .filter(|d| Path::new(d).is_absolute())
    {
        Some(home) => Ok(Path::new(&home).join(fallback).join("vibecheck")),
        None => Err(Stop::Usage(format!(
            "neither {var} nor HOME is set to an absolute path"
        ))),
    }
}

/// Who `validate` and `show` accept as signer: this machine's own
/// public key, and, only when a `trusted_keys` file exists in the config dir
/// or `--trusted-key` files are given, the keys they list (strict mode).
pub fn load_trust(w: &World, extra: &[PathBuf]) -> Result<Trust, Stop> {
    let dir = config_dir(w)?;
    let own_file = dir.join(PUBLIC_KEY_FILE);
    let own = if w.fs.exists(&own_file).map_err(internal)? {
        let text = read_text(w, &own_file, MAX_KEY_FILE_BYTES)?;
        Some(
            decode_public_key(&text)
                .map_err(|e| Stop::Usage(format!("{}: {e}", own_file.display())))?,
        )
    } else {
        None
    };
    let shared = dir.join(TRUSTED_KEYS_FILE);
    let mut files: Vec<PathBuf> = Vec::new();
    if w.fs.exists(&shared).map_err(internal)? {
        files.push(shared);
    }
    files.extend(extra.iter().cloned());
    if files.is_empty() {
        return Ok(Trust { own, listed: None });
    }
    let mut listed = Vec::new();
    for file in files {
        let text = read_text(w, &file, MAX_KEY_FILE_BYTES)?;
        let parsed = parse_trusted_keys(&text)
            .map_err(|e| Stop::Usage(format!("{}: {e}", file.display())))?;
        listed.extend(parsed);
    }
    Ok(Trust {
        own,
        listed: Some(listed),
    })
}

/// This machine's signing key, created on first use so `verify` needs no
/// setup. Returns a note for the user when it was just created. Keeps
/// an existing key; a lost private key cannot be recovered.
pub fn ensure_signing_key(w: &World) -> Result<(SigningKey, Option<String>), Stop> {
    let dir = config_dir(w)?;
    let private = dir.join(SIGNING_KEY_FILE);
    let (key, created) = if w.fs.exists(&private).map_err(internal)? {
        let text = read_text(w, &private, MAX_KEY_FILE_BYTES)?;
        (decode_signing_key(&text).map_err(Stop::Usage)?, false)
    } else {
        w.fs.create_dir_all(&dir).map_err(internal)?;
        let bytes =
            w.fs.read_exact(Path::new("/dev/urandom"), 32)
                .map_err(internal)?;
        let seed: [u8; 32] = bytes
            .try_into()
            .map_err(|_| Stop::Internal("short read from /dev/urandom".into()))?;
        let key = signing_key_from_seed(seed);
        w.fs.write_atomic(&private, encode_signing_key(&key).as_bytes(), true)
            .map_err(internal)?;
        (key, true)
    };
    let public = key.verifying_key();
    let public_file = dir.join(PUBLIC_KEY_FILE);
    w.fs.write_atomic(&public_file, encode_public_key(&public).as_bytes(), false)
        .map_err(internal)?;
    let note = created.then(|| {
        format!(
            "made a signing key for this machine: {}\n",
            private.display()
        )
    });
    Ok((key, note))
}

pub fn read_text(w: &World, path: &Path, max: u64) -> Result<String, Stop> {
    let bytes =
        w.fs.read(path, max)
            .map_err(|e| Stop::Usage(format!("{}: {e}", path.display())))?;
    String::from_utf8(bytes).map_err(|_| Stop::Usage(format!("{} is not UTF-8", path.display())))
}

/// Makes `path` absolute against `cwd` and refuses `..`, so prefix checks are sound.
pub fn absolute(cwd: &Path, path: &Path) -> Result<PathBuf, Stop> {
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(Stop::Usage(format!(
            "{}: paths with '..' are not accepted",
            path.display()
        )));
    }
    Ok(if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    })
}

/// A short random hex string for unique temp names.
pub fn random_suffix(w: &World) -> Result<String, Stop> {
    let bytes =
        w.fs.read_exact(Path::new("/dev/urandom"), 8)
            .map_err(internal)?;
    Ok(hex(&bytes))
}
