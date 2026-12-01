#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Each test names a way the reader could give a false pass.

use base64::Engine as _;
use ed25519_dalek::{Signer as _, SigningKey};
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};

use vibecheck_runtime::claims::ClaimsFile;
use vibecheck_runtime::judge::{judge, Report, Standing};
use vibecheck_runtime::record::{self, Source, Subject};
use vibecheck_runtime::sources::check_record;

const LOCAL: [u8; 32] = [1; 32];
const PROD: [u8; 32] = [2; 32];
const SAYS: &str = "A user's saved links are never shown to another user.";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn public(seed: [u8; 32]) -> String {
    b64(SigningKey::from_bytes(&seed).verifying_key().as_bytes())
}

fn defined() -> Vec<vibecheck_core::claims::Claim> {
    vibecheck_core::claims::parse(
        format!(
            "version = 0\n\n[[claim]]\nid = \"entries-stay-private\"\nsays = \"{SAYS}\"\nrequired_strength = \"observed\"\n\n[claim.runtime]\nprobes = [\"inbox.rows\", \"api.entries\"]\nmin_observations = 10\n"
        )
        .as_bytes(),
    )
    .unwrap()
}

fn claims_file() -> ClaimsFile {
    ClaimsFile::parse(
        &format!(
            r#"
version = 0
app = "keepsake"

[[evidence_key]]
environment = "local"
public_key = "{}"

[[evidence_key]]
environment = "production"
public_key = "{}"

[not_covered]
entries-stay-private = ["the MCP tools"]
"#,
            public(LOCAL),
            public(PROD)
        ),
        &defined(),
    )
    .unwrap()
}

fn obs(id: u64, env: &str, probe: &str, checked: u64, violated: u64) -> Value {
    json!({
        "id": id, "claim": "entries-stay-private", "probe": probe, "environment": env,
        "release": "c738471b6beb9420c63dd4428f8aaaefbb16b8bf", "source_dirty": false,
        "boot": "0011223344556677", "from_ms": 1000 + id, "to_ms": 2000 + id,
        "checked": checked, "violated": violated
    })
}

fn payload(env: &str, says: &str, observations: Vec<Value>) -> Value {
    json!({
        "schema": "vibecheck/runtime-evidence/v0", "app": "keepsake", "environment": env,
        "exported_at_ms": 9000, "from_ms": 0, "to_ms": 9000,
        "exporter": {"release": "c738471", "source_dirty": false, "boot": "ff"},
        "claims": {"entries-stay-private": says},
        "observations": observations
    })
}

fn sign(seed: [u8; 32], payload: &Value) -> Vec<u8> {
    let key = SigningKey::from_bytes(&seed);
    let text = payload.to_string();
    let public = key.verifying_key();
    let key_id: String = Sha256::digest(public.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    json!({
        "payload": text, "alg": "ed25519", "key_id": key_id,
        "public_key": b64(public.as_bytes()),
        "sig": b64(&key.sign(text.as_bytes()).to_bytes())
    })
    .to_string()
    .into_bytes()
}

fn run(files: Vec<Vec<u8>>) -> Report {
    let named: Vec<_> = files
        .into_iter()
        .enumerate()
        .map(|(i, b)| (format!("f{i}.json"), b))
        .collect();
    judge(&claims_file(), &named)
}

fn standing(r: &Report) -> Standing {
    r.claims[0].standing
}

fn both_probes(env: &str, n: u64) -> Vec<Value> {
    vec![
        obs(1, env, "inbox.rows", n, 0),
        obs(2, env, "api.entries", n, 0),
    ]
}

#[test]
fn enough_clean_checks_on_every_probe_hold() {
    let r = run(vec![sign(
        PROD,
        &payload("production", SAYS, both_probes("production", 6)),
    )]);
    assert_eq!(standing(&r), Standing::Holding);
    assert!(r.clean());
}

#[test]
fn one_violation_contradicts_however_many_checks_held() {
    let mut o = both_probes("production", 1000);
    o.push(obs(3, "production", "api.entries", 1, 1));
    let r = run(vec![sign(PROD, &payload("production", SAYS, o))]);
    assert_eq!(standing(&r), Standing::Contradicted);
    assert!(!r.clean());
}

#[test]
fn a_violation_still_contradicts_when_the_claim_was_reworded() {
    let o = vec![obs(1, "production", "inbox.rows", 5, 1)];
    let r = run(vec![sign(PROD, &payload("production", "softer words", o))]);
    assert_eq!(standing(&r), Standing::Contradicted);
}

#[test]
fn checks_under_other_wording_do_not_count_towards_holding() {
    let r = run(vec![sign(
        PROD,
        &payload("production", "softer words", both_probes("production", 50)),
    )]);
    assert_eq!(standing(&r), Standing::NotEnough);
    assert_eq!(r.claims[0].environments["production"].checked_as_worded, 0);
}

#[test]
fn a_probe_that_never_reported_is_not_enough() {
    let o = vec![obs(1, "production", "inbox.rows", 500, 0)];
    let r = run(vec![sign(PROD, &payload("production", SAYS, o))]);
    assert_eq!(standing(&r), Standing::NotEnough);
    assert_eq!(
        r.claims[0].environments["production"].probes_missing,
        ["api.entries"]
    );
}

#[test]
fn one_check_short_of_the_minimum_is_not_enough() {
    let o = vec![
        obs(1, "production", "inbox.rows", 5, 0),
        obs(2, "production", "api.entries", 4, 0),
    ];
    let r = run(vec![sign(PROD, &payload("production", SAYS, o))]);
    assert_eq!(standing(&r), Standing::NotEnough);
}

#[test]
fn the_local_key_cannot_sign_for_production() {
    let r = run(vec![sign(
        LOCAL,
        &payload("production", SAYS, both_probes("production", 50)),
    )]);
    assert!(!r.files[0].accepted);
    assert_eq!(standing(&r), Standing::NotObserved);
    assert!(!r.clean());
}

#[test]
fn an_edited_payload_is_refused() {
    let good = sign(
        PROD,
        &payload(
            "production",
            SAYS,
            vec![obs(1, "production", "inbox.rows", 5, 1)],
        ),
    );
    let text = String::from_utf8(good)
        .unwrap()
        .replace(r#"\"violated\":1"#, r#"\"violated\":0"#);
    let r = run(vec![text.into_bytes()]);
    assert!(!r.files[0].accepted, "{}", r.files[0].detail);
    assert!(r.files[0].detail.contains("signature"));
    assert!(!r.clean());
}

#[test]
fn local_holding_never_stands_in_for_thin_production_evidence() {
    let r = run(vec![
        sign(LOCAL, &payload("local", SAYS, both_probes("local", 500))),
        sign(
            PROD,
            &payload(
                "production",
                SAYS,
                vec![obs(9, "production", "inbox.rows", 1, 0)],
            ),
        ),
    ]);
    assert_eq!(standing(&r), Standing::NotEnough);
    assert_eq!(r.claims[0].decided_by.as_deref(), Some("production"));
}

#[test]
fn without_production_the_deciding_environment_is_named() {
    let r = run(vec![sign(
        LOCAL,
        &payload("local", SAYS, both_probes("local", 500)),
    )]);
    assert_eq!(standing(&r), Standing::Holding);
    assert_eq!(r.claims[0].decided_by.as_deref(), Some("local"));
}

#[test]
fn overlapping_exports_count_a_row_once() {
    let p = payload("production", SAYS, both_probes("production", 4));
    let r = run(vec![sign(PROD, &p), sign(PROD, &p)]);
    assert_eq!(r.claims[0].environments["production"].checked, 8);
    assert_eq!(standing(&r), Standing::NotEnough);
}

#[test]
fn the_same_row_with_different_counts_is_a_problem() {
    let r = run(vec![
        sign(
            PROD,
            &payload(
                "production",
                SAYS,
                vec![obs(1, "production", "inbox.rows", 5, 0)],
            ),
        ),
        sign(
            PROD,
            &payload(
                "production",
                SAYS,
                vec![obs(1, "production", "inbox.rows", 50, 0)],
            ),
        ),
    ]);
    assert!(!r.clean());
    assert!(r.problems[0].contains("differs"));
}

#[test]
fn more_violations_than_checks_is_refused() {
    let r = run(vec![sign(
        PROD,
        &payload(
            "production",
            SAYS,
            vec![obs(1, "production", "inbox.rows", 1, 2)],
        ),
    )]);
    assert!(!r.files[0].accepted);
}

#[test]
fn an_unlisted_claim_the_app_observes_is_a_problem() {
    let mut o = obs(1, "production", "inbox.rows", 5, 0);
    o["claim"] = json!("something-else");
    let r = run(vec![sign(PROD, &payload("production", SAYS, vec![o]))]);
    assert!(!r.clean());
    assert!(r.problems[0].contains("something-else"));
}

#[test]
fn no_evidence_is_not_observed_and_not_holding() {
    let r = run(vec![sign(PROD, &payload("production", SAYS, vec![]))]);
    assert_eq!(standing(&r), Standing::NotObserved);
}

#[test]
fn not_covered_for_a_claim_without_a_runtime_table_is_an_error() {
    let text = "version = 0\napp = \"keepsake\"\n[not_covered]\nother = [\"x\"]\n";
    assert!(ClaimsFile::parse(text, &defined())
        .unwrap_err()
        .contains("no [claim.runtime]"));
    assert_eq!(claims_file().claims[0].not_covered, ["the MCP tools"]);
    assert_eq!(claims_file().claims[0].environment, "production");
}

fn subject(env: &str) -> Subject<'_> {
    Subject {
        repo: "https://github.com/example/keepsake",
        commit: "c738471b6beb9420c63dd4428f8aaaefbb16b8bf",
        tree_hash: "15dca7b050e5aad48610b0d48a0fcdb73ea02dbf",
        deps_sha256: "00",
        environment: env,
        tool: "test",
    }
}

fn build(r: &Report, env: &str) -> Result<Value, String> {
    record::build(
        &defined()[0],
        &r.claims[0],
        &subject(env),
        &[],
        1_800_000_000_000,
        &SigningKey::from_bytes(&[7; 32]),
    )
    .map(|b| serde_json::from_slice(&b).unwrap())
}

#[test]
fn records_say_holds_or_broken_and_refuse_thin_evidence() {
    let holding = run(vec![sign(
        PROD,
        &payload("production", SAYS, both_probes("production", 6)),
    )]);
    let rec = build(&holding, "production").unwrap();
    assert_eq!(rec["outcome"], "holds");
    assert_eq!(rec["strength"], "observed");
    assert_eq!(rec["claim"]["claim_sha256"], defined()[0].sha256().unwrap());
    assert_eq!(rec["body"]["observations"], 12);

    let mut o = both_probes("production", 6);
    o.push(obs(3, "production", "api.entries", 1, 1));
    let broken = run(vec![sign(PROD, &payload("production", SAYS, o))]);
    assert_eq!(build(&broken, "production").unwrap()["outcome"], "broken");

    let thin = run(vec![sign(
        PROD,
        &payload(
            "production",
            SAYS,
            vec![obs(1, "production", "inbox.rows", 1, 0)],
        ),
    )]);
    assert_eq!(
        build(&thin, "production").unwrap()["outcome"],
        "inconclusive"
    );
}

#[test]
fn a_local_record_says_it_is_not_production() {
    let r = run(vec![sign(
        LOCAL,
        &payload("local", SAYS, both_probes("local", 6)),
    )]);
    let rec = build(&r, "local").unwrap();
    let lines: Vec<String> = serde_json::from_value(rec["not_proven"].clone()).unwrap();
    assert!(lines
        .iter()
        .any(|l| l.contains("that the app behaves this way in production")));
}

fn record_with_log(file: &[u8], env: &str) -> (Value, Vec<(String, Vec<u8>)>) {
    let r = run(vec![file.to_vec()]);
    let key_id: String = Sha256::digest(SigningKey::from_bytes(&PROD).verifying_key().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let source = Source {
        log_path: "logs/app-0.json".into(),
        sha256: String::new(),
        key_id,
    };
    let bytes = record::build(
        &defined()[0],
        &r.claims[0],
        &subject(env),
        &[source],
        1_800_000_000_000,
        &SigningKey::from_bytes(&[7; 32]),
    )
    .unwrap();
    (
        serde_json::from_slice(&bytes).unwrap(),
        vec![("logs/app-0.json".into(), file.to_vec())],
    )
}

#[test]
fn a_record_is_rederived_from_the_apps_signed_logs() {
    let file = sign(
        PROD,
        &payload("production", SAYS, both_probes("production", 6)),
    );
    let (rec, logs) = record_with_log(&file, "production");
    check_record(&rec, &logs, &claims_file()).unwrap();

    let mut edited = rec.clone();
    edited["body"]["violations"] = json!(0);
    edited["body"]["observations"] = json!(13);
    assert!(check_record(&edited, &logs, &claims_file())
        .unwrap_err()
        .contains("observations"));

    let mut lifted = rec.clone();
    lifted["body"]["min_observations"] = json!(1);
    assert!(check_record(&lifted, &logs, &claims_file()).is_err());

    let broken = sign(
        PROD,
        &payload(
            "production",
            SAYS,
            vec![obs(1, "production", "inbox.rows", 6, 1)],
        ),
    );
    let swapped = vec![("logs/app-0.json".to_string(), broken)];
    assert!(check_record(&rec, &swapped, &claims_file())
        .unwrap_err()
        .contains("outcome"));

    let forged = sign(
        LOCAL,
        &payload("production", SAYS, both_probes("production", 6)),
    );
    let forged_logs = vec![("logs/app-0.json".to_string(), forged)];
    assert!(check_record(&rec, &forged_logs, &claims_file()).is_err());
}

#[test]
fn a_pin_replaces_every_key_in_the_file() {
    let file = sign(
        PROD,
        &payload("production", SAYS, both_probes("production", 6)),
    );
    let mut pinned = claims_file();
    pinned
        .pin(&[format!("production={}", public(LOCAL))])
        .unwrap();
    let named = vec![("f.json".to_string(), file.clone())];
    assert!(
        !judge(&pinned, &named).files[0].accepted,
        "the file's production key still counted"
    );

    let mut repinned = claims_file();
    repinned
        .pin(&[format!("production={}", public(PROD))])
        .unwrap();
    assert!(judge(&repinned, &named).files[0].accepted);
    assert!(claims_file().pin(&["production".into()]).is_err());
}

#[test]
fn violations_are_listed_by_observation_id() {
    let mut o = both_probes("production", 6);
    o.push(obs(7, "production", "api.entries", 1, 1));
    let r = run(vec![sign(PROD, &payload("production", SAYS, o))]);
    let ids: Vec<u64> = r.claims[0].environments["production"]
        .violation_ids
        .iter()
        .copied()
        .collect();
    assert_eq!(ids, [7]);
}

#[test]
fn a_claim_in_both_layouts_is_an_error() {
    let text = "version = 0\napp = \"keepsake\"\n[[claim]]\nid = \"entries-stay-private\"\nprobes = [\"p\"]\nmin_checks = 1\n";
    assert!(ClaimsFile::parse(text, &defined())
        .unwrap_err()
        .contains("defined twice"));
}

#[test]
fn a_broken_key_in_the_file_does_not_stop_a_pinned_check() {
    let bad = format!(
        "version = 0\napp = \"keepsake\"\n[[evidence_key]]\nenvironment = \"production\"\npublic_key = \"{}\"\n",
        b64(&[1; 31])
    );
    assert!(ClaimsFile::parse(&bad, &defined()).is_err());
    let pinned =
        ClaimsFile::parse_pinned(&bad, &defined(), &[format!("production={}", public(PROD))])
            .unwrap();
    let file = sign(
        PROD,
        &payload("production", SAYS, both_probes("production", 6)),
    );
    let r = judge(&pinned, &[("f.json".to_string(), file)]);
    assert_eq!(standing(&r), Standing::Holding);

    let other = sign(
        LOCAL,
        &payload("production", SAYS, both_probes("production", 6)),
    );
    let refused = judge(&pinned, &[("f.json".to_string(), other)]);
    assert!(
        refused.files[0].detail.contains("not listed or pinned"),
        "{}",
        refused.files[0].detail
    );
}
