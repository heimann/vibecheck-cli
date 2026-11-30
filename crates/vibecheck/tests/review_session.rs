//! Claim `review-signs-with-its-session` (claims.toml). Kept in its own file
//! so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used, clippy::let_underscore_must_use)]
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::keys::{
    decode_public_key, encode_public_key, encode_signing_key, key_id, sign, signing_key_from_seed,
    verify,
};

const BIN: &str = env!("CARGO_BIN_EXE_vibecheck");
const LEDGER_SEED: [u8; 32] = [7; 32];
const SESSION_SEED: [u8; 32] = [9; 32];

fn run(root: &Path, program: &str, args: &[&str]) -> (bool, String) {
    let out = Command::new(program)
        .args(args)
        .current_dir(root.join("repo"))
        .env("HOME", root)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_CACHE_HOME")
        .env_remove("VIBECHECK_SESSION")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

const CLAIMS: &str = r#"version = 0
[[claim]]
id = "big"
says = "Orders of 100 or more get 10 off."
depends_on = ["price.py"]
[claim.test]
run = "python3 -m unittest -q test_big"
files = ["test_big.py"]
fails_with = "AssertionError"
"#;

const TEST: &str = "import unittest\nfrom price import discount\n\nclass T(unittest.TestCase):\n    def test_big(self):\n        self.assertEqual(discount(150), 140)\n        self.assertEqual(discount(50), 50)\n";

/// What `vibecheck login` leaves behind for an agent: the ledger's signed
/// statement for a session key, and that key.
fn sign_in(root: &Path) {
    let ledger = signing_key_from_seed(LEDGER_SEED);
    let session = signing_key_from_seed(SESSION_SEED);
    let lpk = encode_public_key(&ledger.verifying_key())
        .trim_end()
        .to_string();
    let lid = key_id(&ledger.verifying_key());
    let pk = encode_public_key(&session.verifying_key())
        .trim_end()
        .to_string();
    let mut st = json!({"schema": "vibecheck/session/v0", "session_id": "s_0123", "public_key": pk,
        "key_id": key_id(&session.verifying_key()), "team": "acme", "account": "octo", "kind": "agent",
        "issued_at": "2026-01-01T00:00:00.000Z", "expires_at": "2999-01-01T00:00:00.000Z",
        "ledger_id": lid, "signature": {"alg": "ed25519", "key_id": lid, "public_key": lpk, "sig": ""}});
    st["signature"]["sig"] = json!(sign(&ledger, &signing_bytes(&st).unwrap()));
    let dir = root.join(".config/vibecheck");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("session.json"), st.to_string()).unwrap();
    let key_file = dir.join("session_key");
    std::fs::write(&key_file, encode_signing_key(&session)).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&key_file, std::fs::Permissions::from_mode(0o600)).unwrap();
}

fn setup(name: &str, signed_in: bool) -> PathBuf {
    let root = std::env::temp_dir().join(format!("vibecheck-rsess-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("repo")).unwrap();
    let write = |p: &str, t: &str| std::fs::write(root.join("repo").join(p), t).unwrap();
    run(&root, "git", &["init", "-q", "-b", "main", "."]);
    write(".gitignore", ".vibecheck/\n__pycache__/\n");
    write("vibecheck.toml", "version = 0\n[env]\npass = [\"PATH\"]\n[[check]]\nid = \"t\"\nkind = \"test\"\nrun = \"true\"\nrequired = true\n");
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "base"]);
    run(&root, "git", &["checkout", "-qb", "change"]);
    write(
        "price.py",
        "def discount(total):\n    if total >= 100:\n        return total - 10\n    return total\n",
    );
    write("test_big.py", TEST);
    write("claims.toml", CLAIMS);
    run(&root, "git", &["add", "-A"]);
    run(&root, "git", &["commit", "-qm", "change"]);
    if signed_in {
        sign_in(&root);
    }
    root
}

fn review(root: &Path, session: Option<&str>) -> (bool, String, Option<Value>) {
    let mut args = vec!["review", "--max-mutants", "2", "--out", ".vibecheck/r"];
    if let Some(s) = session {
        args.extend(["--session", s]);
    }
    let (ok, out) = run(root, BIN, &args);
    let record = std::fs::read(root.join("repo/.vibecheck/r/evidence/big/record.json"))
        .ok()
        .map(|b| serde_json::from_slice(&b).unwrap());
    (ok, out, record)
}

/// The session id, when the record's session block is the ledger's
/// statement and that session's key (not the producer's) signed the record,
/// and the producer signature covers the block. Checked here from scratch.
fn session_of(r: &Value) -> Option<String> {
    let st = &r["session"]["statement"];
    let ledger = signing_key_from_seed(LEDGER_SEED).verifying_key();
    verify(
        &ledger,
        &signing_bytes(st).ok()?,
        st["signature"]["sig"].as_str()?,
    )
    .ok()?;
    let key = decode_public_key(st["public_key"].as_str()?).ok()?;
    if key.key_id == r["signature"]["key_id"].as_str()? {
        return None;
    }
    let mut unsigned = r.clone();
    unsigned.as_object_mut()?.remove("signature");
    unsigned["session"].as_object_mut()?.remove("sig");
    verify(
        &key.key,
        &canonical_bytes(&unsigned).ok()?,
        r["session"]["sig"].as_str()?,
    )
    .ok()?;
    let producer = decode_public_key(r["signature"]["public_key"].as_str()?).ok()?;
    verify(
        &producer.key,
        &signing_bytes(r).ok()?,
        r["signature"]["sig"].as_str()?,
    )
    .ok()?;
    st["session_id"].as_str().map(str::to_string)
}

fn not_proven(r: &Value) -> Vec<String> {
    r["not_proven"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn a_signed_in_review_signs_with_its_session_and_names_it() {
    let root = setup("in", true);
    let (_, out, record) = review(&root, None);
    let (added, added_out) = run(
        &root,
        BIN,
        &["evidence", "add", ".vibecheck/r/evidence/big"],
    );
    let (refused, refused_out, refused_record) = {
        let _ = std::fs::remove_dir_all(root.join("repo/.vibecheck/r"));
        review(&root, Some("someone-else"))
    };
    let _ = std::fs::remove_dir_all(&root);
    let Some(record) = record else {
        panic!("CLAIM-FAILED: the signed-in review wrote no record: {out}");
    };
    assert_eq!(
        session_of(&record).as_deref(),
        Some("s_0123"),
        "CLAIM-FAILED: the signed-in review's record carries no session block its session signed"
    );
    assert_eq!(
        record["body"]["reviewer_session"].as_str(),
        Some("s_0123"),
        "CLAIM-FAILED: the record names a different reviewer session than the one that signed it"
    );
    assert!(
        added,
        "CLAIM-FAILED: vibecheck's own record check refused the signed-in review: {added_out}"
    );
    let np = not_proven(&record);
    assert!(
        np.iter()
            .any(|l| l == vibecheck_core::session::NOT_PROVEN_WINDOW)
            && np
                .iter()
                .any(|l| l == vibecheck_core::session::NOT_PROVEN_PEOPLE),
        "CLAIM-FAILED: a session record does not say what its session leaves unproven: {np:?}"
    );
    assert!(
        !refused && refused_record.is_none() && refused_out.contains("s_0123"),
        "CLAIM-FAILED: a signed-in review accepted a different --session: {refused_out}"
    );
}

#[test]
fn a_review_without_a_session_is_unchanged() {
    let root = setup("out", false);
    let (_, out, record) = review(&root, Some("r"));
    let _ = std::fs::remove_dir_all(&root);
    let Some(record) = record else {
        panic!("CLAIM-FAILED: the review wrote no record: {out}");
    };
    let np = not_proven(&record);
    assert!(
        record.get("session").is_none()
            && record["body"]["reviewer_session"].as_str() == Some("r")
            && !np
                .iter()
                .any(|l| l == vibecheck_core::session::NOT_PROVEN_WINDOW),
        "CLAIM-FAILED: a review without a session changed: {record}"
    );
}
