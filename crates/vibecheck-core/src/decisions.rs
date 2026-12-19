//! Local history only. A decision is not evidence that a claim holds.
use crate::claims::Claim;
use crate::limits::MAX_DECISION_BYTES;
use crate::traits::Fallible;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Serialize, Deserialize, PartialEq)]
pub enum Source {
    Account,
    Amp {
        thread: String,
        message: u64,
    },
    Codex {
        session: String,
        turn: usize,
    },
    Issue {
        url: String,
        author: String,
        body: String,
    },
    Assumption {
        request: usize,
    },
}

#[derive(Serialize, Deserialize)]
struct Decision {
    commit: String,
    recorded: String,
    source: Source,
    text: String,
    claims: Vec<String>,
    removed: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retired: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    archived: Vec<String>,
}

impl Decision {
    fn active(&self) -> bool {
        self.removed.is_none()
    }

    fn show(&self, id: usize, full: bool) -> String {
        let label = match &self.source {
            Source::Account => "Agent’s account".to_string(),
            Source::Amp { thread, message } => {
                format!("Amp message {message} · https://ampcode.com/threads/{thread}")
            }
            Source::Codex { session, turn } => format!("Codex user message {turn} · {session}"),
            Source::Issue { author, url, .. } => format!("GitHub issue by @{author} · {url}"),
            Source::Assumption { request } => format!("Assumption for #{request}"),
        };
        let mut out = format!("#{id}  {label}: {:?}\n", self.text);
        if let (true, Source::Issue { body, .. }) = (full, &self.source) {
            for line in body.lines() {
                out += &format!("    | {line:?}\n");
            }
        }
        let links = if self.claims.is_empty() {
            "no linked claims".into()
        } else {
            self.claims.join(", ")
        };
        out += &format!("    {:.12} · {} · {links}\n", self.commit, self.recorded);
        if let Some(at) = &self.removed {
            out += &format!("    removed {at}\n");
            if !self.retired.is_empty() {
                out += &format!("    Retired: {}\n", self.retired.join(", "));
                for path in &self.archived {
                    out += &format!("    Archived: {path:?}\n");
                }
            }
        }
        out
    }
}

#[derive(Serialize, Deserialize, Default)]
pub struct Log {
    entries: Vec<Decision>,
}

pub struct Removal {
    id: usize,
    preview: String,
    pub claims: BTreeSet<String>,
    pub files: Vec<String>,
}

impl Log {
    pub fn list(&self, all: bool) -> String {
        let mut out = String::new();
        for (i, d) in self.entries.iter().enumerate() {
            if all || d.active() {
                out += &d.show(i + 1, all);
            }
        }
        if out.is_empty() {
            out += "No active decisions in this clone.\n";
        }
        out
    }

    pub fn add(
        &mut self,
        commit: &str,
        now: &str,
        source: Source,
        text: &str,
        flags: &[&str],
        claims: &[Claim],
    ) -> Fallible<String> {
        let mut out = String::new();
        let mut request = None;
        let mut current = (source, text, Vec::new());
        let mut rest = flags;
        loop {
            while let ["--claim", id, tail @ ..] = rest {
                if !claims.iter().any(|c| c.id == *id) {
                    return Err(format!("no claim {id:?} at HEAD"));
                }
                current.2.push(id.to_string());
                rest = tail;
            }
            let (source, text, mut links) = current;
            if text.trim().is_empty() || text.len() > MAX_DECISION_BYTES {
                return Err("empty or oversized decision".into());
            }
            links.sort();
            links.dedup();
            let index = match self.entries.iter().position(|d| {
                d.commit == commit && d.source == source && d.text == text && d.claims == links
            }) {
                Some(i) => i,
                None => {
                    self.entries.push(Decision {
                        commit: commit.into(),
                        recorded: now.into(),
                        source,
                        text: text.into(),
                        claims: links,
                        removed: None,
                        retired: Vec::new(),
                        archived: Vec::new(),
                    });
                    self.entries.len() - 1
                }
            };
            out += &self.entries[index].show(index + 1, false);
            if rest.is_empty() {
                return Ok(out);
            }
            let ["--assumed", choice, tail @ ..] = rest else {
                return Err("expected --claim <id> or --assumed <text>".into());
            };
            current = (
                Source::Assumption {
                    request: *request.get_or_insert(index + 1),
                },
                choice,
                Vec::new(),
            );
            rest = tail;
        }
    }

    fn active(&self, id: usize) -> Fallible<&Decision> {
        self.entries
            .get(id.checked_sub(1).ok_or("invalid decision number")?)
            .filter(|d| d.active())
            .ok_or("no such active decision".into())
    }

    pub fn origin(&self, id: usize) -> Fallible<&str> {
        Ok(&self.active(id)?.commit)
    }

    /// A surviving claim protects all its prerequisites, even through a chain.
    fn exclusive(
        &self,
        id: usize,
        d: &Decision,
        claims: &[Claim],
        introduced: &[Claim],
    ) -> BTreeSet<String> {
        let mut retire: BTreeSet<_> = claims
            .iter()
            .filter(|c| {
                d.claims.contains(&c.id)
                    && introduced.contains(c)
                    && !self.entries.iter().enumerate().any(|(i, other)| {
                        i + 1 != id && other.active() && other.claims.contains(&c.id)
                    })
            })
            .map(|c| c.id.clone())
            .collect();
        for _ in 0..claims.len() {
            let before = retire.len();
            for c in claims {
                if !retire.contains(&c.id) {
                    for need in &c.needs {
                        retire.remove(need);
                    }
                }
            }
            if retire.len() == before {
                break;
            }
        }
        retire
    }

    pub fn plan(&self, id: usize, claims: &[Claim], introduced: &[Claim]) -> Fallible<Removal> {
        let d = self.active(id)?;
        let retire = self.exclusive(id, d, claims, introduced);
        let preview = self.preview(id - 1, d, claims, introduced, &retire);
        Ok(Removal {
            id,
            preview,
            claims: retire,
            files: Vec::new(),
        })
    }

    pub fn remove(
        &mut self,
        plan: &Removal,
        head: &str,
        now: &str,
        confirm: Option<&str>,
    ) -> Fallible<String> {
        let id = plan.id;
        let mut out = plan.preview.clone();
        for path in &plan.files {
            out += &format!("  Move {path} to {path}.retired to stop Node test discovery.\n");
        }
        let hash = crate::digest::sha256_hex(format!("{head}\n{out}").as_bytes());
        let token = &hash[..12];
        match confirm {
            None => Ok(format!(
                "{out}To confirm: vibecheck decisions remove {id} --confirm {token}\n"
            )),
            Some(t) if t == token => {
                let entry = self.entries.get_mut(id - 1).ok_or("missing decision")?;
                entry.removed = Some(now.into());
                entry.retired = plan.claims.iter().cloned().collect();
                entry.archived = plan
                    .files
                    .iter()
                    .map(|path| format!("{path}.retired"))
                    .collect();
                Ok(format!(
                    "Removed #{id}. See history with vibecheck decisions --all.\n"
                ))
            }
            _ => Err("confirmation mismatch; preview removal again".into()),
        }
    }

    fn preview(
        &self,
        index: usize,
        d: &Decision,
        claims: &[Claim],
        introduced: &[Claim],
        retire: &BTreeSet<String>,
    ) -> String {
        let mut out = format!("Remove from active decisions?\n{}", d.show(index + 1, true));
        let mut affected: BTreeSet<_> = d.claims.iter().cloned().collect();
        for name in &affected {
            if !claims.iter().any(|c| c.id == *name) {
                out += &format!("  {name}: absent at HEAD\n");
            }
        }
        // Follow reverse `needs` edges, including chains and shared dependencies.
        for _ in 0..claims.len() {
            let before = affected.len();
            for c in claims {
                if c.needs.iter().any(|n| affected.contains(n)) {
                    affected.insert(c.id.clone());
                }
            }
            if affected.len() == before {
                break;
            }
        }
        for c in claims.iter().filter(|c| affected.contains(&c.id)) {
            let action = if retire.contains(&c.id) {
                "Retire"
            } else {
                "Keep"
            };
            let reason = if !d.claims.contains(&c.id) {
                "dependent claim"
            } else if !introduced.contains(c) {
                "existing, changed or unverified origin"
            } else if retire.contains(&c.id) {
                "only this decision"
            } else {
                "another decision or claim needs it"
            };
            out += &format!("  {action} {} ({reason}): {:?}\n", c.id, c.says);
            for path in c.files() {
                out += &format!("    test: {path:?}\n");
            }
        }
        for (i, other) in self.entries.iter().enumerate() {
            if i != index
                && other.active()
                && (other.commit == d.commit || other.claims.iter().any(|c| affected.contains(c)))
            {
                out += &format!("Still active: {}", other.show(i + 1, false));
            }
        }
        if retire.is_empty() {
            out += "No checks will stop. Only the local log changes.\n";
        } else {
            out += "This commits the listed retirements to claims.toml. Vibecheck stops running those claims. Other suites may still run any test not explicitly moved below.\n";
        }
        out
    }
}

/// Preserve the original TOML rather than serializing defaults into unrelated claims.
pub fn retire_claims(
    bytes: &[u8],
    claims: &[Claim],
    retire: &BTreeSet<String>,
) -> Fallible<String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "invalid claims.toml")?;
    let mut out = String::new();
    let mut keep = true;
    let mut entries = claims.iter();
    for line in text.split_inclusive('\n') {
        if line.split('#').next().unwrap_or_default().trim() == "[[claim]]" {
            keep = !retire.contains(&entries.next().ok_or("ambiguous claim headers")?.id);
        }
        if keep || line.trim_start().starts_with('#') || line.trim().is_empty() {
            out += line;
        }
    }
    if !keep {
        out.truncate(out.trim_end_matches(['\r', '\n']).len());
        out += if text.contains("\r\n") { "\r\n" } else { "\n" };
    }
    let kept = claims.iter().filter(|c| !retire.contains(&c.id));
    if entries.next().is_some() || !crate::claims::parse(out.as_bytes())?.iter().eq(kept) {
        return Err("cannot safely edit this claims.toml layout".into());
    }
    Ok(out)
}
