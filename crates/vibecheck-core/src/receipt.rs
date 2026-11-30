//! Ledger receipts (`receipt.json`): the countersignature a vibecheck ledger
//! returns for a document it stored. Pure checking only.
//!
//! A receipt is valid for a document when all of these hold:
//! - it is canonical JSON with exactly the fields of `vibecheck/receipt/v0`;
//! - its signature and its tree head's signature verify with the same key,
//!   and the tree head names that key as `ledger_id`;
//! - its entry hashes the document's exact file bytes and names the key
//!   that signed the document;
//! - `ledger_checked` and `not_checked` split the fixed list of words, each
//!   word in exactly one;
//! - the entry's leaf (RFC 6962: sha256(0x00 || canonical entry)) is in the
//!   tree head's root by the inclusion proof (RFC 9162 section 2.1.3.2).
//!
//! It proves the ledger saw exactly these bytes at that time and checked what
//! it lists, never more. A receipt from a key nobody pinned proves nothing.

use serde_json::Value;
use sha2::{Digest as _, Sha256};

use crate::bundle::{canonical_bytes, signing_bytes, SIGNATURE_ALG};
use crate::digest::{is_lower_hex, sha256_hex};
use crate::keys::{decode_public_key, encode_public_key, verify, TrustedKey};
use crate::limits::{MAX_LOG_ENTRIES, MAX_PROOF_HASHES, MAX_RECEIPT_BYTES};

pub const RECEIPT_FILE: &str = "receipt.json";
pub const SCHEMA: &str = "vibecheck/receipt/v0";
pub const ENTRY_SCHEMA: &str = "vibecheck/ledger-entry/v0";
/// An entry written after the ledger re-ran the document itself: v0 plus `rerun`.
pub const RERUN_ENTRY_SCHEMA: &str = "vibecheck/ledger-entry/v1";
pub const RERUN_FILE_KEYS: [&str; 12] = [
    "differences",
    "finished_at",
    "not_rerun",
    "of_entry",
    "outcome",
    "reason",
    "started_at",
    "steps",
    "validate",
    "vibecheck_sha256",
    "worker_bundle_sha256",
    "worker_key_id",
];
pub const TREE_HEAD_SCHEMA: &str = "vibecheck/tree-head/v0";
pub const LEDGER_KEYS_FILE: &str = "ledger_keys";

/// Everything a ledger could check, from the contract. A receipt lists each
/// word in exactly one of `ledger_checked` and `not_checked`.
pub const WORDS: [&str; 7] = [
    "canonical_form",
    "producer_signature",
    "outcome_recomputed",
    "logs_hashed",
    "tree_matches",
    "claim_matches_repo",
    "re_ran",
];

/// What a valid receipt says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub ledger_key_id: String,
    /// The receipt's key is one of the pinned ledger keys.
    pub pinned: bool,
    pub leaf_index: u64,
    pub tree_size: u64,
    pub received_at: String,
    pub submitter: String,
    pub ledger_checked: Vec<String>,
    pub not_checked: Vec<String>,
    /// For a re-run entry: `agrees`, `disagrees` or `could_not_run`, and why.
    pub rerun: Option<(String, String)>,
}

impl Receipt {
    /// The ledger ran the evidence itself, not only checked what it was sent.
    pub fn re_ran(&self) -> bool {
        self.ledger_checked.iter().any(|w| w == "re_ran")
    }
}

/// Checks `receipt` (the bytes of `receipt.json`) for `document` (the exact
/// file bytes it countersigns). The ledger's key must be in `pinned`.
pub fn check(receipt: &[u8], document: &[u8], pinned: &[TrustedKey]) -> Result<Receipt, String> {
    let r = check_unpinned(receipt, document)?;
    if !pinned.iter().any(|k| k.key_id == r.ledger_key_id) {
        return Err(format!(
            "receipt is signed by ledger key {}, which is not pinned (--ledger-key or a \
             ledger_keys file)",
            r.ledger_key_id
        ));
    }
    Ok(Receipt { pinned: true, ..r })
}

/// Like `check`, but accepts any ledger key. The result has `pinned: false`
/// and shows only that the receipt is well formed; it proves nothing about
/// who countersigned.
pub fn check_unpinned(receipt: &[u8], document: &[u8]) -> Result<Receipt, String> {
    checked(receipt, &sha256_hex(document), Some(document))
}

/// Checks `receipt` for the document whose file bytes hash to
/// `document_sha256`, without the document: the ledger's signatures, the
/// inclusion proof, and that the entry names that hash. `pinned` is set when
/// the ledger's key is in `pinned`; an unpinned key is not an error here.
///
/// This proves nothing about the document's bytes or what it says: not its
/// schema, not who signed it, not that it exists. Use `check` whenever the
/// document is at hand. It is for a log reader shown only another team's
/// entry, whose document it may not see.
pub fn check_by_hash(
    receipt: &[u8],
    document_sha256: &str,
    pinned: &[TrustedKey],
) -> Result<Receipt, String> {
    if !is_lower_hex(document_sha256, 64) {
        return Err("document_sha256 is not 64 lowercase hex digits".into());
    }
    Ok(pinned_in(checked(receipt, document_sha256, None)?, pinned))
}

/// A ledger log entry as a reader sees it listed: `receipt` must check out
/// for exactly the `listed` entry (the same entry, not one like it), and when
/// the document is at hand, its bytes must be the ones the entry names and
/// carry a valid signature by the producer key the entry names. Without the
/// document this proves what `check_by_hash` proves and nothing about the
/// document. `pinned` is set when the ledger's key is in `pinned`.
pub fn check_listed(
    receipt: &[u8],
    listed: &Value,
    document: Option<&[u8]>,
    pinned: &[TrustedKey],
) -> Result<Receipt, String> {
    let r = match document {
        Some(doc) => {
            let r = checked(receipt, &sha256_hex(doc), Some(doc))?;
            let value: Value = serde_json::from_slice(doc)
                .map_err(|e| format!("the document is not JSON: {e}"))?;
            check_signed(&value, "document")?;
            r
        }
        None => check_by_hash(
            receipt,
            listed["document_sha256"].as_str().unwrap_or_default(),
            &[],
        )?,
    };
    if parse_canonical(receipt)?["entry"] != *listed {
        return Err("the receipt is for a different entry than the one listed".into());
    }
    Ok(pinned_in(r, pinned))
}

/// `r` with `pinned` set by whether its ledger key is one of `pinned`.
pub fn pinned_in(r: Receipt, pinned: &[TrustedKey]) -> Receipt {
    let is_pinned = pinned.iter().any(|k| k.key_id == r.ledger_key_id);
    Receipt {
        pinned: is_pinned,
        ..r
    }
}

fn checked(
    receipt: &[u8],
    document_sha256: &str,
    document: Option<&[u8]>,
) -> Result<Receipt, String> {
    let value = parse_canonical(receipt)?;
    exact_keys(
        &value,
        &[
            "entry",
            "inclusion_proof",
            "schema",
            "signature",
            "tree_head",
        ],
        "receipt",
    )?;
    if value["schema"] != SCHEMA {
        return Err(format!("receipt schema is not {SCHEMA:?}"));
    }
    let key = check_signed(&value, "receipt")?;
    let head = &value["tree_head"];
    tree_head_signed_by(head, &key)?;
    let entry = &value["entry"];
    let (checked, not_checked, rerun) = check_entry(entry, document_sha256, document)?;
    let (leaf_index, tree_size) = check_inclusion(&value["inclusion_proof"], entry, head)?;
    Ok(Receipt {
        ledger_key_id: key.key_id,
        pinned: false,
        leaf_index,
        tree_size,
        received_at: string(entry, "received_at")?,
        submitter: string(entry, "submitter")?,
        ledger_checked: checked,
        not_checked,
        rerun,
    })
}

fn parse_canonical(bytes: &[u8]) -> Result<Value, String> {
    if bytes.len() as u64 > MAX_RECEIPT_BYTES {
        return Err(format!(
            "{RECEIPT_FILE} is larger than {MAX_RECEIPT_BYTES} bytes"
        ));
    }
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("{RECEIPT_FILE} is not JSON: {e}"))?;
    let mut canonical = canonical_bytes(&value)?;
    canonical.push(b'\n');
    if canonical != bytes {
        return Err(format!("{RECEIPT_FILE} is not in canonical form"));
    }
    Ok(value)
}

fn exact_keys(v: &Value, keys: &[&str], name: &str) -> Result<(), String> {
    let object = v.as_object().ok_or(format!("{name} is not an object"))?;
    if object.len() != keys.len() || keys.iter().any(|k| !object.contains_key(*k)) {
        return Err(format!("{name} must have exactly: {}", keys.join(", ")));
    }
    Ok(())
}

fn string(v: &Value, field: &str) -> Result<String, String> {
    v[field]
        .as_str()
        .map(str::to_string)
        .ok_or(format!("entry.{field} is not a string"))
}

/// Checks the `signature` envelope of `v` and returns the key that made it.
pub(crate) fn check_signed(v: &Value, name: &str) -> Result<TrustedKey, String> {
    let s = &v["signature"];
    exact_keys(
        s,
        &["alg", "key_id", "public_key", "sig"],
        &format!("{name}.signature"),
    )?;
    if s["alg"] != SIGNATURE_ALG {
        return Err(format!("{name}.signature.alg is not {SIGNATURE_ALG:?}"));
    }
    let public = s["public_key"].as_str().unwrap_or_default();
    let key = decode_public_key(public).map_err(|e| format!("{name}.signature.public_key: {e}"))?;
    if encode_public_key(&key.key).trim_end() != public {
        return Err(format!(
            "{name}.signature.public_key is not canonical base64"
        ));
    }
    if s["key_id"] != key.key_id.as_str() {
        return Err(format!(
            "{name}.signature.key_id is not the SHA-256 of its public key"
        ));
    }
    let message = signing_bytes(v)?;
    verify(&key.key, &message, s["sig"].as_str().unwrap_or_default())
        .map_err(|_| format!("{name} signature does not match"))?;
    Ok(key)
}

fn tree_head_signed_by(head: &Value, key: &TrustedKey) -> Result<(), String> {
    exact_keys(
        head,
        &[
            "issued_at",
            "ledger_id",
            "root",
            "schema",
            "signature",
            "size",
        ],
        "tree_head",
    )?;
    if head["schema"] != TREE_HEAD_SCHEMA {
        return Err(format!("tree_head schema is not {TREE_HEAD_SCHEMA:?}"));
    }
    let head_key = check_signed(head, "tree_head")?;
    if head_key.key_id != key.key_id || head["ledger_id"] != key.key_id.as_str() {
        return Err("tree_head is not signed by the key that signed the receipt".into());
    }
    Ok(())
}

type Checked = (Vec<String>, Vec<String>, Option<(String, String)>);

const ENTRY_KEYS: [&str; 9] = [
    "document_schema",
    "document_sha256",
    "ledger_checked",
    "not_checked",
    "producer_key_id",
    "received_at",
    "schema",
    "subject",
    "submitter",
];

fn check_entry(
    entry: &Value,
    document_sha256: &str,
    document: Option<&[u8]>,
) -> Result<Checked, String> {
    let rerun_entry = entry["schema"] == RERUN_ENTRY_SCHEMA;
    if !rerun_entry && entry["schema"] != ENTRY_SCHEMA {
        return Err(format!(
            "entry schema is not {ENTRY_SCHEMA:?} or {RERUN_ENTRY_SCHEMA:?}"
        ));
    }
    let mut keys = ENTRY_KEYS.to_vec();
    if rerun_entry {
        keys.push("rerun");
    }
    exact_keys(entry, &keys, "entry")?;
    if entry["document_sha256"] != document_sha256 {
        return Err("receipt is for a different document (document_sha256 differs)".into());
    }
    if let Some(document) = document {
        let doc: Value = serde_json::from_slice(document)
            .map_err(|e| format!("countersigned document is not JSON: {e}"))?;
        if entry["document_schema"] != doc["schema"] {
            return Err("entry.document_schema differs from the document's schema".into());
        }
        if entry["producer_key_id"] != doc["signature"]["key_id"] {
            return Err("entry.producer_key_id is not the key that signed the document".into());
        }
    }
    let (checked, not_checked) = split_words(&entry["ledger_checked"], &entry["not_checked"])?;
    let rerun = if rerun_entry {
        Some(check_rerun(&entry["rerun"], &checked)?)
    } else {
        None
    };
    if rerun.is_none() && checked.iter().any(|w| w == "re_ran") {
        return Err("entry says re_ran but records no re-run".into());
    }
    Ok((checked, not_checked, rerun))
}

/// `re_ran` is in `ledger_checked` exactly when the re-run agreed.
fn check_rerun(rerun: &Value, checked: &[String]) -> Result<(String, String), String> {
    exact_keys(rerun, &RERUN_FILE_KEYS, "entry.rerun")?;
    let outcome = rerun["outcome"].as_str().unwrap_or_default();
    if !["agrees", "disagrees", "could_not_run"].contains(&outcome) {
        return Err("entry.rerun.outcome is not agrees, disagrees or could_not_run".into());
    }
    if (outcome == "agrees") != checked.iter().any(|w| w == "re_ran") {
        return Err(
            "entry lists re_ran as checked without a re-run that agrees, or the reverse".into(),
        );
    }
    let reason = rerun["reason"]
        .as_str()
        .ok_or("entry.rerun.reason is not a string")?;
    Ok((outcome.to_string(), reason.to_string()))
}

/// Each word of `WORDS` in exactly one list, and nothing else.
fn split_words(checked: &Value, not_checked: &Value) -> Result<(Vec<String>, Vec<String>), String> {
    let list = |v: &Value, name: &str| -> Result<Vec<String>, String> {
        v.as_array()
            .ok_or(format!("entry.{name} is not a list"))?
            .iter()
            .map(|w| {
                w.as_str()
                    .map(str::to_string)
                    .ok_or(format!("entry.{name} holds a non-string"))
            })
            .collect()
    };
    let a = list(checked, "ledger_checked")?;
    let b = list(not_checked, "not_checked")?;
    if a.len() + b.len() != WORDS.len() {
        return Err("ledger_checked and not_checked must split the fixed list of words".into());
    }
    for word in WORDS {
        let count = a.iter().chain(b.iter()).filter(|w| *w == word).count();
        if count != 1 {
            return Err(format!(
                "{word:?} must be in exactly one of ledger_checked and not_checked"
            ));
        }
    }
    Ok((a, b))
}

fn check_inclusion(proof: &Value, entry: &Value, head: &Value) -> Result<(u64, u64), String> {
    exact_keys(
        proof,
        &["hashes", "leaf_index", "tree_size"],
        "inclusion_proof",
    )?;
    let index = proof["leaf_index"]
        .as_u64()
        .ok_or("leaf_index is not a count")?;
    let size = proof["tree_size"]
        .as_u64()
        .ok_or("tree_size is not a count")?;
    if head["size"].as_u64() != Some(size) {
        return Err("inclusion_proof.tree_size differs from tree_head.size".into());
    }
    let hashes = proof["hashes"]
        .as_array()
        .ok_or("inclusion_proof.hashes is not a list")?;
    if hashes.len() > MAX_PROOF_HASHES {
        return Err(format!(
            "inclusion proof has more than {MAX_PROOF_HASHES} hashes"
        ));
    }
    let path: Vec<[u8; 32]> = hashes
        .iter()
        .map(|h| unhex32(h.as_str().unwrap_or_default()))
        .collect::<Result<_, _>>()?;
    let root = unhex32(head["root"].as_str().unwrap_or_default())?;
    if !verify_inclusion(&leaf_hash(entry)?, index, size, &path, &root) {
        return Err("inclusion proof does not lead to the tree head's root".into());
    }
    Ok((index, size))
}

/// A ledger tree head as a reader checked it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeHead {
    pub ledger_key_id: String,
    /// The head's key is one of the pinned ledger keys.
    pub pinned: bool,
    pub size: u64,
    pub root: String,
    pub issued_at: String,
}

/// Checks a signed tree head (`vibecheck/tree-head/v0`): exactly its fields,
/// signed by the key it names as `ledger_id`. `pinned` is set when that key
/// is in `pinned`; an unpinned key is not an error here, and proves nothing
/// about which ledger it is.
pub fn check_tree_head(head: &Value, pinned: &[TrustedKey]) -> Result<TreeHead, String> {
    let key = check_signed(head, "tree_head")?;
    tree_head_signed_by(head, &key)?;
    unhex32(head["root"].as_str().unwrap_or_default())?;
    Ok(TreeHead {
        pinned: pinned.iter().any(|k| k.key_id == key.key_id),
        ledger_key_id: key.key_id,
        size: head["size"]
            .as_u64()
            .ok_or("tree_head.size is not a count")?,
        root: string(head, "root")?,
        issued_at: string(head, "issued_at")?,
    })
}

/// An entry's leaf: RFC 6962 sha256(0x00 || canonical entry), the one
/// inclusion proofs are checked against.
pub fn leaf_hash(entry: &Value) -> Result<[u8; 32], String> {
    let mut input = vec![0u8];
    input.extend(canonical_bytes(entry)?);
    Ok(sha256(&input))
}

/// The RFC 6962 tree hash of `leaves`, in order; sha256 of nothing when
/// there are none. Built level by level, a lone last node carried up as is,
/// which gives the same root as the RFC's recursive split. No recursion.
pub fn root_of(leaves: &[[u8; 32]]) -> [u8; 32] {
    if leaves.is_empty() {
        return sha256(&[]);
    }
    let mut level = leaves.to_vec();
    // Each pass halves the level, so this runs at most 64 times.
    while level.len() > 1 {
        level = level
            .chunks(2)
            .map(|pair| match pair {
                [l, r] => node_hash(l, r),
                [one, ..] => *one,
                [] => sha256(&[]),
            })
            .collect();
    }
    level[0]
}

/// A ledger's whole log as a reader lists it: the signed tree head checks
/// out, and the entries, in the order listed, rebuild exactly its root at
/// its size. A dropped, added, edited or reordered entry fails.
pub fn check_log(
    head: &Value,
    entries: &[Value],
    pinned: &[TrustedKey],
) -> Result<TreeHead, String> {
    let h = check_tree_head(head, pinned)?;
    if entries.len() > MAX_LOG_ENTRIES {
        return Err(format!("the log lists more than {MAX_LOG_ENTRIES} entries"));
    }
    if entries.len() as u64 != h.size {
        return Err(format!(
            "the log lists {} entries but its tree head says {}",
            entries.len(),
            h.size
        ));
    }
    let leaves: Vec<[u8; 32]> = entries.iter().map(leaf_hash).collect::<Result<_, _>>()?;
    if unhex32(&h.root)? != root_of(&leaves) {
        return Err("the listed entries do not rebuild the tree head's root".into());
    }
    Ok(h)
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let digest = Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(digest.as_slice());
    out
}

fn node_hash(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32] {
    let mut input = Vec::with_capacity(65);
    input.push(1u8);
    input.extend_from_slice(left);
    input.extend_from_slice(right);
    sha256(&input)
}

/// RFC 9162 section 2.1.3.2. Bounded: each step shifts `sn` right, and the
/// inner loop runs at most 64 times.
pub fn verify_inclusion(
    leaf: &[u8; 32],
    index: u64,
    size: u64,
    path: &[[u8; 32]],
    root: &[u8; 32],
) -> bool {
    if index >= size {
        return false;
    }
    let (mut fnode, mut snode, mut r) = (index, size - 1, *leaf);
    for p in path {
        if snode == 0 {
            return false;
        }
        if fnode & 1 == 1 || fnode == snode {
            r = node_hash(p, &r);
            while fnode & 1 == 0 && fnode != 0 {
                fnode >>= 1;
                snode >>= 1;
            }
        } else {
            r = node_hash(&r, p);
        }
        fnode >>= 1;
        snode >>= 1;
    }
    snode == 0 && r == *root
}

fn unhex32(s: &str) -> Result<[u8; 32], String> {
    if !is_lower_hex(s, 64) {
        return Err("hash is not 64 lowercase hex digits".into());
    }
    let mut out = [0u8; 32];
    for (i, pair) in s.as_bytes().chunks(2).enumerate() {
        let digit = |b: u8| {
            if b.is_ascii_digit() {
                b - b'0'
            } else {
                b - b'a' + 10
            }
        };
        out[i] = digit(pair[0]) << 4 | digit(pair[1]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::parse_trusted_keys;

    // Made by the Phoenix ledger (the server repo) from bundles the Rust CLI wrote:
    // three documents, so the third receipt's proof has two hashes.
    const LEDGER_KEY: &str = include_str!("../testdata/receipt/ledger_key.pub");
    const DOC: &[u8] = include_bytes!("../testdata/receipt/attestation.json");
    const RECEIPT: &[u8] = include_bytes!("../testdata/receipt/receipt.json");
    const OTHER_DOC: &[u8] = include_bytes!("../testdata/receipt/other.json");

    const AGREES_DOC: &[u8] = include_bytes!("../testdata/receipt/rerun-agrees.json");
    const AGREES: &[u8] = include_bytes!("../testdata/receipt/rerun-agrees.receipt.json");
    // The real bundle plus a required check that never runs at that commit,
    // re-signed with the agent's own key; `validate` accepts it.
    const FORGED_DOC: &[u8] = include_bytes!("../testdata/receipt/rerun-forged.json");
    const FORGED: &[u8] = include_bytes!("../testdata/receipt/rerun-forged.receipt.json");

    fn pinned() -> Vec<TrustedKey> {
        parse_trusted_keys(LEDGER_KEY).unwrap()
    }

    #[test]
    fn a_receipt_from_the_elixir_ledger_checks_out() {
        let r = check(RECEIPT, DOC, &pinned()).unwrap();
        assert!(r.pinned && !r.re_ran());
        assert_eq!((r.leaf_index, r.tree_size), (2, 3));
        assert_eq!(r.ledger_checked.len() + r.not_checked.len(), WORDS.len());
    }

    #[test]
    fn an_unpinned_ledger_or_another_document_is_refused() {
        assert!(check(RECEIPT, DOC, &[]).unwrap_err().contains("not pinned"));
        assert!(!check_unpinned(RECEIPT, DOC).unwrap().pinned);
        assert!(check(RECEIPT, OTHER_DOC, &pinned())
            .unwrap_err()
            .contains("different document"));
    }

    #[test]
    fn a_receipt_checks_by_hash_without_its_document() {
        let sha = sha256_hex(DOC);
        let r = check_by_hash(RECEIPT, &sha, &pinned()).unwrap();
        assert!(r.pinned);
        assert_eq!((r.leaf_index, r.tree_size), (2, 3));
        assert!(!check_by_hash(RECEIPT, &sha, &[]).unwrap().pinned);
        assert!(check_by_hash(RECEIPT, &sha256_hex(OTHER_DOC), &pinned())
            .unwrap_err()
            .contains("different document"));
        let text = std::str::from_utf8(RECEIPT).unwrap();
        let moved = text.replacen("\"leaf_index\":2", "\"leaf_index\":1", 1);
        assert_ne!(moved, text);
        assert!(check_by_hash(moved.as_bytes(), &sha, &pinned()).is_err());
        assert!(check_by_hash(RECEIPT, "nope", &pinned()).is_err());
    }

    #[test]
    fn a_listed_entry_checks_only_against_its_own_receipt_and_document() {
        let entry = parse_canonical(RECEIPT).unwrap()["entry"].clone();
        let r = check_listed(RECEIPT, &entry, Some(DOC), &pinned()).unwrap();
        assert!(r.pinned);
        assert!(!check_listed(RECEIPT, &entry, None, &[]).unwrap().pinned);
        // Another entry listed beside this receipt.
        let mut other = entry.clone();
        other["submitter"] = Value::from("someone-else");
        assert!(check_listed(RECEIPT, &other, None, &pinned())
            .unwrap_err()
            .contains("different entry"));
        // Another document than the one the entry names.
        assert!(check_listed(RECEIPT, &entry, Some(OTHER_DOC), &pinned()).is_err());
    }

    fn signed_head(key: &ed25519_dalek::SigningKey, leaves: &[[u8; 32]], size: u64) -> Value {
        use crate::keys::{encode_public_key, key_id, sign};
        let vk = key.verifying_key();
        let mut head = serde_json::json!({
            "schema": TREE_HEAD_SCHEMA, "ledger_id": key_id(&vk), "size": size,
            "root": crate::digest::hex(&root_of(leaves)), "issued_at": "2026-11-29T10:00:00.000Z",
        });
        let sig = sign(key, &canonical_bytes(&head).unwrap());
        head["signature"] = serde_json::json!({
            "alg": SIGNATURE_ALG, "key_id": key_id(&vk),
            "public_key": encode_public_key(&vk).trim_end(), "sig": sig,
        });
        head
    }

    #[test]
    fn root_of_matches_rfc_6962() {
        let leaf = |b: u8| leaf_hash(&Value::from(b)).unwrap();
        let (a, b, c, d, e) = (leaf(1), leaf(2), leaf(3), leaf(4), leaf(5));
        assert_eq!(root_of(&[]), sha256(&[]));
        assert_eq!(root_of(&[a]), a);
        assert_eq!(root_of(&[a, b]), node_hash(&a, &b));
        assert_eq!(root_of(&[a, b, c]), node_hash(&node_hash(&a, &b), &c));
        let abcd = node_hash(&node_hash(&a, &b), &node_hash(&c, &d));
        assert_eq!(root_of(&[a, b, c, d, e]), node_hash(&abcd, &e));
        // The fixture receipt's entry is leaf 2 of 3 under the Elixir ledger's root.
        let r = parse_canonical(RECEIPT).unwrap();
        assert!(check_tree_head(&r["tree_head"], &pinned()).unwrap().pinned);
    }

    #[test]
    fn a_log_checks_out_only_complete_in_order_under_its_signed_head() {
        let key = crate::keys::signing_key_from_seed([7; 32]);
        let entries: Vec<Value> = (0..5).map(|i| serde_json::json!({ "n": i })).collect();
        let leaves: Vec<[u8; 32]> = entries.iter().map(|e| leaf_hash(e).unwrap()).collect();
        let head = signed_head(&key, &leaves, 5);
        let mine = vec![TrustedKey {
            key_id: crate::keys::key_id(&key.verifying_key()),
            key: key.verifying_key(),
        }];
        assert!(check_log(&head, &entries, &mine).unwrap().pinned);
        assert!(!check_log(&head, &entries, &[]).unwrap().pinned);
        let mut swapped = entries.clone();
        swapped.swap(1, 2);
        assert!(check_log(&head, &swapped, &mine).is_err());
        assert!(check_log(&head, &entries[..4], &mine).is_err());
        let mut dropped = entries.clone();
        dropped.remove(1);
        dropped.push(serde_json::json!({ "n": 9 }));
        assert!(check_log(&head, &dropped, &mine).is_err());
        let mut edited = head.clone();
        edited["size"] = Value::from(4);
        assert!(check_log(&edited, &entries[..4], &mine).is_err());
    }

    #[test]
    fn any_edit_to_the_receipt_is_refused() {
        let text = std::str::from_utf8(RECEIPT).unwrap();
        // Claiming one more check the ledger did not do breaks its signature.
        let inflated = text.replacen(
            "\"ledger_checked\":[\"canonical_form\"",
            "\"ledger_checked\":[\"re_ran\",\"canonical_form\"",
            1,
        );
        assert_ne!(inflated, text);
        assert!(check(inflated.as_bytes(), DOC, &pinned()).is_err());
        let moved = text.replacen("\"leaf_index\":2", "\"leaf_index\":1", 1);
        assert_ne!(moved, text);
        assert!(check(moved.as_bytes(), DOC, &pinned()).is_err());
        let spaced = text.replacen(':', ": ", 1);
        assert!(check(spaced.as_bytes(), DOC, &pinned())
            .unwrap_err()
            .contains("canonical"));
    }

    #[test]
    fn inclusion_rejects_wrong_positions_and_sizes() {
        let leaf = [7u8; 32];
        let sib = [9u8; 32];
        let root = node_hash(&sib, &leaf);
        assert!(verify_inclusion(&leaf, 1, 2, &[sib], &root));
        assert!(!verify_inclusion(&leaf, 0, 2, &[sib], &root));
        assert!(!verify_inclusion(&leaf, 1, 3, &[sib], &root));
        assert!(!verify_inclusion(&leaf, 2, 2, &[sib], &root));
        assert!(verify_inclusion(&leaf, 0, 1, &[], &leaf));
        assert!(!verify_inclusion(&leaf, 0, 1, &[sib], &leaf));
    }

    #[test]
    fn a_rerun_that_agreed_says_re_ran_and_one_that_disagreed_does_not() {
        let ok = check(AGREES, AGREES_DOC, &pinned()).unwrap();
        assert!(ok.re_ran());
        assert_eq!(ok.rerun.as_ref().map(|r| r.0.as_str()), Some("agrees"));
        let caught = check(FORGED, FORGED_DOC, &pinned()).unwrap();
        assert!(!caught.re_ran());
        let (outcome, reason) = caught.rerun.unwrap();
        assert_eq!(outcome, "disagrees");
        assert!(reason.contains("check security"), "{reason}");
    }

    /// Re-signs a receipt's entry, tree head and receipt with `key`, as a
    /// ledger holding that key could, so only the entry's own rules decide.
    fn resign(
        receipt: &[u8],
        key: &ed25519_dalek::SigningKey,
        edit: impl Fn(&mut Value),
    ) -> Vec<u8> {
        use crate::digest::base64_encode;
        let mut v: Value = serde_json::from_slice(receipt).unwrap();
        edit(&mut v["entry"]);
        let mut leaf = vec![0u8];
        leaf.extend(canonical_bytes(&v["entry"]).unwrap());
        let root = crate::digest::hex(&sha256(&leaf));
        v["inclusion_proof"] = serde_json::json!({"hashes": [], "leaf_index": 0, "tree_size": 1});
        let public = key.verifying_key();
        let envelope = |v: &Value| {
            serde_json::json!({
                "alg": "ed25519",
                "key_id": crate::keys::key_id(&public),
                "public_key": base64_encode(public.as_bytes()),
                "sig": crate::keys::sign(key, &signing_bytes(v).unwrap()),
            })
        };
        v["tree_head"]["size"] = 1.into();
        v["tree_head"]["root"] = root.into();
        v["tree_head"]["ledger_id"] = crate::keys::key_id(&public).into();
        v["tree_head"]["signature"] = Value::Null;
        let sig = envelope(&v["tree_head"]);
        v["tree_head"]["signature"] = sig;
        v["signature"] = Value::Null;
        let sig = envelope(&v);
        v["signature"] = sig;
        let mut out = canonical_bytes(&v).unwrap();
        out.push(b'\n');
        out
    }

    #[test]
    fn a_signed_receipt_claiming_re_ran_over_a_disagreement_is_refused() {
        let key = crate::keys::signing_key_from_seed([3; 32]);
        let mine = vec![TrustedKey {
            key_id: crate::keys::key_id(&key.verifying_key()),
            key: key.verifying_key(),
        }];
        let unchanged = resign(FORGED, &key, |_| {});
        assert!(check(&unchanged, FORGED_DOC, &mine).is_ok());
        let lying = resign(FORGED, &key, |e| {
            e["ledger_checked"]
                .as_array_mut()
                .unwrap()
                .push("re_ran".into());
            let not = e["not_checked"].as_array_mut().unwrap();
            not.retain(|w| w != "re_ran");
        });
        assert!(check(&lying, FORGED_DOC, &mine)
            .unwrap_err()
            .contains("re_ran"));
        let no_rerun = resign(RECEIPT, &key, |e| {
            e["ledger_checked"]
                .as_array_mut()
                .unwrap()
                .push("re_ran".into());
            e["not_checked"]
                .as_array_mut()
                .unwrap()
                .retain(|w| w != "re_ran");
        });
        assert!(check(&no_rerun, DOC, &mine).unwrap_err().contains("re_ran"));
        let extra = resign(AGREES, &key, |e| e["rerun"]["extra"] = 1.into());
        assert!(check(&extra, AGREES_DOC, &mine).is_err());
    }
}
