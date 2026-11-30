//! Settings outside the repo that a check can change and that change what
//! later runs do, such as the global git config. Verify fingerprints them
//! before the first step and after the last, and a run that changed any says
//! so: it warns and names them in what the bundle does not prove. It never
//! changes the verdict. Only hashes are kept, never contents.

use std::path::{Path, PathBuf};

use crate::digest::sha256_hex;
use crate::traits::World;

/// Under `$HOME`. Shown as `~/<path>`.
pub const WATCHED: &[&str] = &[
    ".gitconfig",
    ".config/git/config",
    ".npmrc",
    ".yarnrc",
    ".yarnrc.yml",
    ".cargo/config.toml",
    ".cargo/config",
    ".config/pip/pip.conf",
    ".pip/pip.conf",
    ".gemrc",
    ".hgrc",
    ".bashrc",
    ".bash_profile",
    ".profile",
    ".zshrc",
    ".zshenv",
    ".ssh/config",
    ".netrc",
];

/// The most a run records: every watched file and `$XDG_CONFIG_HOME/git/config`.
pub const MAX_CHANGED: usize = WATCHED.len() + 1;

/// Larger files are compared by their size only.
const MAX_READ_BYTES: u64 = 4 * 1024 * 1024;

/// Each watched file's name and what it held: a hash, `absent`, or `unreadable`.
pub type Fingerprint = Vec<(String, String)>;

fn watched(w: &World) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    let home = w
        .proc
        .env_var("HOME")
        .filter(|h| Path::new(h).is_absolute());
    if let Some(home) = home {
        for rel in WATCHED {
            out.push((format!("~/{rel}"), Path::new(&home).join(rel)));
        }
    }
    let xdg = w
        .proc
        .env_var("XDG_CONFIG_HOME")
        .filter(|x| Path::new(x).is_absolute());
    if let Some(xdg) = xdg {
        out.push((
            "$XDG_CONFIG_HOME/git/config".to_string(),
            Path::new(&xdg).join("git/config"),
        ));
    }
    out
}

pub fn fingerprint(w: &World) -> Fingerprint {
    watched(w)
        .into_iter()
        .map(|(name, path)| {
            let state = match w.fs.exists(&path) {
                Ok(false) => "absent".to_string(),
                Ok(true) => match w.fs.read(&path, MAX_READ_BYTES) {
                    Ok(bytes) => sha256_hex(&bytes),
                    Err(_) => "unreadable".to_string(),
                },
                Err(_) => "unreadable".to_string(),
            };
            (name, state)
        })
        .collect()
}

/// The files whose state differs, or that only one fingerprint names.
pub fn changed(before: &Fingerprint, after: &Fingerprint) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for (name, state) in before {
        if after.iter().find(|(n, _)| n == name).map(|(_, s)| s) != Some(state) {
            out.push(name.clone());
        }
    }
    for (name, _) in after {
        if !before.iter().any(|(n, _)| n == name) && !out.contains(name) {
            out.push(name.clone());
        }
    }
    out.truncate(MAX_CHANGED);
    out
}

/// A bundle's list is short and names files; validate refuses anything else.
pub fn check_names(names: &[String]) -> Result<(), String> {
    if names.len() > MAX_CHANGED || names.iter().any(|n| n.is_empty() || n.len() > 64) {
        return Err("environment.global_settings_changed is not a short list of file names".into());
    }
    Ok(())
}

/// The line for what a bundle does not prove, when any changed.
pub fn not_proven_line(changed: &[String]) -> Option<String> {
    (!changed.is_empty()).then(|| {
        format!(
            "that the checks left global settings alone: {} changed during the run, which can \
             change what this and later runs do",
            changed.join(", ")
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fp(items: &[(&str, &str)]) -> Fingerprint {
        items
            .iter()
            .map(|(n, s)| ((*n).to_string(), (*s).to_string()))
            .collect()
    }

    #[test]
    fn names_edited_created_and_deleted_files_only() {
        let before = fp(&[
            ("~/.gitconfig", "a"),
            ("~/.npmrc", "absent"),
            ("~/.netrc", "c"),
        ]);
        let after = fp(&[("~/.gitconfig", "b"), ("~/.npmrc", "d"), ("~/.netrc", "c")]);
        assert_eq!(changed(&before, &after), ["~/.gitconfig", "~/.npmrc"]);
        let gone = fp(&[
            ("~/.gitconfig", "a"),
            ("~/.npmrc", "absent"),
            ("~/.netrc", "absent"),
        ]);
        assert_eq!(changed(&before, &gone), ["~/.netrc"]);
        assert!(changed(&before, &before).is_empty());
        assert!(not_proven_line(&[]).is_none());
    }
}
