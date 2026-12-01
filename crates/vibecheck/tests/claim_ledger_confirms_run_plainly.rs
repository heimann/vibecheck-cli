//! Claim `lookup-asks-the-team-server-plainly` (claims.toml).
#![allow(clippy::unwrap_used, clippy::too_many_lines)]
mod claims_common;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use claims_common::Repo;
use serde_json::{json, Value};
use vibecheck_core::bundle::{canonical_bytes, signing_bytes};
use vibecheck_core::digest::sha256_hex;
use vibecheck_core::keys::{encode_public_key, key_id, sign, signing_key_from_seed};
use vibecheck_core::receipt::{ENTRY_SCHEMA, RERUN_ENTRY_SCHEMA, SCHEMA, TREE_HEAD_SCHEMA, WORDS};

const CHECKED: &[&str] = &["canonical_form", "producer_signature", "logs_hashed"];
const PINNED: [u8; 32] = [7; 32];
const OTHER: [u8; 32] = [9; 32];

fn signed(mut v: Value, seed: [u8; 32]) -> Value {
    let k = &signing_key_from_seed(seed);
    v["signature"] = json!({"alg": "ed25519", "key_id": key_id(&k.verifying_key()),
        "public_key": encode_public_key(&k.verifying_key()).trim_end(), "sig": ""});
    v["signature"]["sig"] = sign(k, &signing_bytes(&v).unwrap()).into();
    v
}

/// The receipt a ledger with key `seed` would return for `doc`, from `team`.
fn receipt(doc: &[u8], seed: [u8; 32], team: &str) -> Vec<u8> {
    receipt_with(doc, seed, team, None)
}

/// A re-run receipt for `doc` whose re-run had `outcome`. The team server
/// appends re-run entries itself, so their sender is "ledger", as on the
/// real server (store.ex `append_rerun`), not the team.
fn rerun_receipt(doc: &[u8], outcome: &str) -> Vec<u8> {
    receipt_with(doc, PINNED, "ledger", Some(outcome))
}

fn receipt_with(doc: &[u8], seed: [u8; 32], team: &str, rerun: Option<&str>) -> Vec<u8> {
    let k = &signing_key_from_seed(seed);
    let d: Value = serde_json::from_slice(doc).unwrap();
    let s = &d["subject"];
    let mut checked: Vec<&str> = CHECKED.to_vec();
    if rerun == Some("agrees") {
        checked.push("re_ran");
    }
    let mut entry = json!({
        "schema": if rerun.is_some() { RERUN_ENTRY_SCHEMA } else { ENTRY_SCHEMA },
        "document_sha256": sha256_hex(doc), "document_schema": d["schema"],
        "producer_key_id": d["signature"]["key_id"], "submitter": team,
        "received_at": "2026-11-29T00:00:00Z",
        "subject": {"repo": s["repo"], "commit": s["head_commit"], "tree_hash": s["tree_hash"]},
        "ledger_checked": checked,
        "not_checked": WORDS.iter().filter(|w| !checked.contains(w)).collect::<Vec<_>>(),
    });
    if let Some(outcome) = rerun {
        entry["rerun"] = json!({"outcome": outcome, "reason": "a check failed in the re-run",
            "differences": [], "finished_at": "2026-11-29T00:01:00Z", "not_rerun": [],
            "of_entry": 0, "started_at": "2026-11-29T00:00:30Z", "steps": [], "validate": null,
            "vibecheck_sha256": null, "worker_bundle_sha256": null, "worker_key_id": null});
    }
    let mut leaf = vec![0u8];
    leaf.extend(canonical_bytes(&entry).unwrap());
    let head = signed(
        json!({"schema": TREE_HEAD_SCHEMA, "ledger_id": key_id(&k.verifying_key()),
        "size": 1, "root": sha256_hex(&leaf), "issued_at": "2026-11-29T00:00:00Z"}),
        seed,
    );
    let r = signed(
        json!({"schema": SCHEMA, "entry": entry,
        "inclusion_proof": {"leaf_index": 0, "tree_size": 1, "hashes": []}, "tree_head": head}),
        seed,
    );
    canonical_bytes(&r).unwrap()
}

type Receipts = Arc<Mutex<HashMap<String, Vec<u8>>>>;

/// Serves `GET /v1/records/<sha256>/receipt` from `receipts`; 404 otherwise.
fn fake_ledger(receipts: Receipts) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                if h.trim().is_empty() {
                    break;
                }
            }
            let path = line.split(' ').nth(1).unwrap_or_default();
            // The first receipt by its hash, the re-run's by "<hash>/rerun".
            let key = path
                .strip_prefix("/v1/records/")
                .map(|p| p.split('?').next().unwrap_or_default())
                .map(|p| p.strip_suffix("/receipt").unwrap_or(p))
                .unwrap_or_default();
            let (status, reply) = match receipts.lock().unwrap().get(key) {
                Some(r) => ("200 OK", r.clone()),
                None => ("404 Not Found", b"{\"error\":\"no such record\"}".to_vec()),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                reply.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&reply).unwrap();
        }
    });
    url
}

#[test]
fn lookup_with_a_ledger_passes_only_for_a_run_it_countersigned() {
    let r = Repo::new("ledger-confirm", &[("b.txt", "b\n")]);
    r.commit(&[("b.txt", "b2\n")]);
    let (code, text) = r.vc(&["verify", "--nothing-to-show", "test"]);
    assert_eq!(code, 0, "{text}");
    let code_commit = r.out(&["rev-parse", "HEAD^"]).trim().to_string();
    let doc = r.show(&format!(".vibecheck/out/{code_commit}/attestation.json"));
    let sha = sha256_hex(&doc);
    let receipts: Receipts = Arc::default();
    let url = fake_ledger(receipts.clone());
    let set = |bytes: Option<Vec<u8>>| {
        let mut m = receipts.lock().unwrap();
        m.clear();
        if let Some(b) = bytes {
            m.insert(sha.clone(), b);
        }
    };
    let ask = |extra: &[&str]| {
        let mut args = vec!["HEAD", "--offline", "--ledger", url.as_str()];
        args.extend_from_slice(extra);
        r.vc(&args)
    };

    // No pinned ledger key: no receipt can count.
    set(Some(receipt(&doc, PINNED, "acme")));
    let (code, text) = ask(&[]);
    assert!(
        code == 8 && text.contains("NOT COUNTERSIGNED"),
        "CLAIM-FAILED: counted a receipt with no ledger key pinned: {code}\n{text}"
    );

    let pin = signing_key_from_seed(PINNED);
    let dir = r.home().join(".config/vibecheck");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("ledger_keys"),
        format!("{}\n", encode_public_key(&pin.verifying_key()).trim_end()),
    )
    .unwrap();

    let (code, text) = ask(&["--ledger-team", "acme"]);
    let key = key_id(&pin.verifying_key());
    let plain = |t: &str| !t.contains("ledger") && !t.contains(&key[..12]) && !t.contains("_");
    assert!(
        code == 0
            && text.contains("[+] COUNTERSIGNED by team server acme; it has not re-run")
            && plain(&text),
        "CLAIM-FAILED: a run the pinned team server countersigned was not confirmed plainly: \
         {code}\n{text}"
    );

    // Its re-run agreed: said on the same line, never "did not re-run".
    receipts
        .lock()
        .unwrap()
        .insert(format!("{sha}/rerun"), rerun_receipt(&doc, "agrees"));
    let (code, text) = ask(&["--ledger-team", "acme"]);
    assert!(
        code == 0
            && text.contains("[+] COUNTERSIGNED and RE-RUN on team server acme")
            && !text.contains("not re-run")
            && plain(&text),
        "CLAIM-FAILED: a run the team server re-ran was not called re-run: {code}\n{text}"
    );

    // Its re-run disagreed: not confirmed.
    receipts
        .lock()
        .unwrap()
        .insert(format!("{sha}/rerun"), rerun_receipt(&doc, "disagrees"));
    let (code, text) = ask(&["--ledger-team", "acme"]);
    assert!(
        code == 8 && text.contains("[X] RE-RUN DISAGREES on team server acme"),
        "CLAIM-FAILED: a run whose re-run disagreed was confirmed: {code}\n{text}"
    );

    let refused = [
        ("no receipt at all", None, vec![]),
        (
            "a receipt from an unpinned key",
            Some(receipt(&doc, OTHER, "acme")),
            vec![],
        ),
        (
            "a receipt from another team",
            Some(receipt(&doc, PINNED, "acme")),
            vec!["--ledger-team", "other"],
        ),
        (
            "a receipt for different bytes",
            Some(receipt(
                &[&doc[..doc.len() - 1], b" \n"].concat(),
                PINNED,
                "acme",
            )),
            vec![],
        ),
    ];
    for (what, bytes, extra) in refused {
        set(bytes);
        let (code, text) = ask(&extra);
        assert!(
            code == 8 && text.contains("[X] NOT COUNTERSIGNED"),
            "CLAIM-FAILED: {what} was counted: {code}\n{text}"
        );
    }

    // A ledger that cannot be reached never passes.
    let (code, text) = r.vc(&["HEAD", "--offline", "--ledger", "http://127.0.0.1:9"]);
    assert_ne!(
        code, 0,
        "CLAIM-FAILED: an unreachable ledger passed\n{text}"
    );

    // Code with no run is not run, ledger or not; the ledger is not asked.
    r.commit(&[("b.txt", "b3\n")]);
    let (code, text) = ask(&[]);
    assert_eq!(code, 5, "CLAIM-FAILED: {text}");
}
