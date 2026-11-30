//! The gate's state in its store: what is live, what was live before, the
//! highest policy serial accepted, and production's contradictions.

use serde::{Deserialize, Serialize};
use serde_json::json;
use vibecheck_core::keys::{decode_public_key, TrustedKey};

use crate::limits::{MAX_HISTORY, MAX_KEYS, MAX_STATE_BYTES};
use crate::traits::{Fallible, Store};

pub const OWNER_KEY: &str = "owner.pub";
pub const POLICY: &str = "policy.toml";
pub const POLICY_SIG: &str = "policy.toml.sig";
pub const STATE: &str = "state.json";
pub const LOG: &str = "log.jsonl";
pub const APPROVALS: &str = "approvals";
pub const EVIDENCE: &str = "evidence";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    /// Counts every decision that changed the state.
    pub seq: u64,
    pub seen_serial: u64,
    pub live: Option<Live>,
    /// Earlier live versions, newest last: rollback targets.
    pub history: Vec<Live>,
    pub flags: Vec<Flag>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Live {
    pub commit: String,
    pub tree: String,
    pub since: String,
    pub seq: u64,
}

/// Production contradicted a claim of what was live.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flag {
    pub at: String,
    pub commit: String,
    pub claims: Vec<String>,
    /// "rolled back to <commit>", "flagged", or "no safe version to roll back to".
    pub action: String,
}

pub fn load(store: &dyn Store) -> Fallible<State> {
    match store.read(STATE, MAX_STATE_BYTES)? {
        None => Ok(State::default()),
        Some(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{STATE}: {e}")),
    }
}

pub fn save(store: &dyn Store, state: &State) -> Fallible<()> {
    assert!(state.history.len() <= MAX_HISTORY);
    let mut bytes = serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    store.write_atomic(STATE, &bytes)
}

/// Makes `next` live, keeping the one before it as a rollback target.
pub fn go_live(state: &mut State, next: Live) {
    if let Some(prev) = state.live.take() {
        state.history.push(prev);
        if state.history.len() > MAX_HISTORY {
            state.history.remove(0);
        }
    }
    state.live = Some(next);
}

pub fn log(
    store: &dyn Store,
    seq: u64,
    at: &str,
    action: &str,
    commit: &str,
    ok: bool,
    reasons: &[String],
) -> Fallible<()> {
    let line = json!({
        "seq": seq,
        "at": at,
        "action": action,
        "commit": commit,
        "ok": ok,
        "reasons": reasons,
    });
    store.append_line(LOG, &line.to_string())
}

pub fn owner(store: &dyn Store) -> Fallible<TrustedKey> {
    let bytes = store
        .read(OWNER_KEY, 4096)?
        .ok_or("the gate has no owner key; run init first")?;
    let text = String::from_utf8(bytes).map_err(|_| "owner key is not UTF-8".to_string())?;
    if text.lines().count() > MAX_KEYS {
        return Err("owner key file is malformed".into());
    }
    decode_public_key(text.trim())
}
