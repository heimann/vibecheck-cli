//! In-memory implementations of the two traits.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use vibecheck_core::digest::sha256_hex;

use crate::traits::{Entry, Fallible, Repo, Store};

fn oid(bytes: &[u8]) -> String {
    sha256_hex(bytes)[..40].to_string()
}

#[derive(Clone)]
struct Commit {
    parents: Vec<String>,
    files: BTreeMap<String, String>,
}

#[derive(Default)]
pub struct MemRepo {
    commits: RefCell<BTreeMap<String, Commit>>,
    blobs: RefCell<BTreeMap<String, Vec<u8>>>,
}

pub type Files = BTreeMap<String, Vec<u8>>;

impl MemRepo {
    pub fn commit(&self, parents: &[String], files: &Files) -> String {
        let mut index = BTreeMap::new();
        let mut text = format!("parents {}\n", parents.join(" "));
        for (path, bytes) in files {
            let id = oid(bytes);
            self.blobs.borrow_mut().insert(id.clone(), bytes.clone());
            text.push_str(&format!("{id} {path}\n"));
            index.insert(path.clone(), id);
        }
        let id = oid(text.as_bytes());
        self.commits.borrow_mut().insert(
            id.clone(),
            Commit {
                parents: parents.to_vec(),
                files: index,
            },
        );
        id
    }

    pub fn content(&self, commit: &str) -> Files {
        let commits = self.commits.borrow();
        let blobs = self.blobs.borrow();
        commits[commit]
            .files
            .iter()
            .map(|(p, o)| (p.clone(), blobs[o].clone()))
            .collect()
    }
}

impl Repo for MemRepo {
    fn resolve(&self, rev: &str) -> Fallible<Option<String>> {
        Ok(self
            .commits
            .borrow()
            .contains_key(rev)
            .then(|| rev.to_string()))
    }

    fn files(&self, rev: &str) -> Fallible<Vec<Entry>> {
        let commits = self.commits.borrow();
        let c = commits.get(rev).ok_or("no such commit")?;
        Ok(c.files
            .iter()
            .map(|(p, o)| Entry {
                path: p.clone(),
                mode: "100644".into(),
                oid: o.clone(),
            })
            .collect())
    }

    fn blob(&self, id: &str, max_bytes: u64) -> Fallible<Vec<u8>> {
        let b = self.blobs.borrow().get(id).cloned().ok_or("no such blob")?;
        if b.len() as u64 > max_bytes {
            return Err("blob too large".into());
        }
        Ok(b)
    }

    fn attested_tree(&self, rev: &str) -> Fallible<String> {
        let mut text = String::new();
        for e in self.files(rev)? {
            if !e.path.starts_with(".vibecheck/") {
                text.push_str(&format!("{} {}\n", e.oid, e.path));
            }
        }
        Ok(oid(text.as_bytes()))
    }

    fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Fallible<bool> {
        let commits = self.commits.borrow();
        let mut seen = BTreeSet::new();
        let mut stack = vec![descendant.to_string()];
        while let Some(c) = stack.pop() {
            if c == ancestor {
                return Ok(true);
            }
            if seen.insert(c.clone()) {
                stack.extend(
                    commits
                        .get(&c)
                        .ok_or("no such commit")?
                        .parents
                        .iter()
                        .cloned(),
                );
            }
        }
        Ok(false)
    }
}

#[derive(Default)]
pub struct MemStore {
    pub files: RefCell<BTreeMap<String, Vec<u8>>>,
}

impl Store for MemStore {
    fn read(&self, name: &str, max_bytes: u64) -> Fallible<Option<Vec<u8>>> {
        match self.files.borrow().get(name) {
            Some(b) if b.len() as u64 > max_bytes => Err(format!("{name} is too large")),
            other => Ok(other.cloned()),
        }
    }

    fn write_atomic(&self, name: &str, bytes: &[u8]) -> Fallible<()> {
        self.files
            .borrow_mut()
            .insert(name.to_string(), bytes.to_vec());
        Ok(())
    }

    fn append_line(&self, name: &str, line: &str) -> Fallible<()> {
        let mut files = self.files.borrow_mut();
        let f = files.entry(name.to_string()).or_default();
        f.extend_from_slice(line.as_bytes());
        f.push(b'\n');
        Ok(())
    }

    fn list(&self, dir: &str) -> Fallible<Vec<String>> {
        let prefix = format!("{dir}/");
        let names: BTreeSet<String> = self
            .files
            .borrow()
            .keys()
            .filter_map(|k| k.strip_prefix(&prefix))
            .filter_map(|rest| rest.split('/').next())
            .map(str::to_string)
            .collect();
        Ok(names.into_iter().collect())
    }
}
