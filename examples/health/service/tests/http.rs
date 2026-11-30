//! The service's own claims, checked by ordinary tests (strength "checked").
#![allow(clippy::unwrap_used, clippy::expect_used)]

use health_core::Store;
use health_service::http::{read_request, Request, Response};
use health_service::{handle, log_line};

const ADA: &str = r#"{"id":7,"name":"Ada Quinlan","mrn":4401,"birth_year":1931,"zip":10027,"diagnosis":250,"notes":"allergic to penicillin","research_consent":true}"#;

fn admin_post(store: &mut Store, body: &str) -> Response {
    let req = Request::new("POST", "/patients", &[("X-Admin", "1")], body.as_bytes());
    handle(store, &req, 2026)
}

fn get(store: &mut Store, path: &str, clinician: &str) -> (Response, String) {
    let req = Request::new("GET", path, &[("X-Clinician", clinician)], b"");
    let resp = handle(store, &req, 2026);
    let line = log_line(&req, &resp);
    (resp, line)
}

fn body(r: &Response) -> String {
    String::from_utf8(r.body.clone()).unwrap()
}

#[test]
fn refused_read_looks_like_missing_patient() {
    let mut store = Store::new();
    assert_eq!(admin_post(&mut store, ADA).status, 201);
    let (refused, _) = get(&mut store, "/patients/7", "3");
    let (missing, _) = get(&mut store, "/patients/8", "3");
    assert_eq!(refused.status, missing.status);
    assert_eq!(refused.body, missing.body);
    assert_eq!(refused.content_type, missing.content_type);
}

#[test]
fn consent_round_trip_over_http() {
    let mut store = Store::new();
    admin_post(&mut store, ADA);
    let grant = Request::new(
        "POST",
        "/consents",
        &[("X-Patient", "7")],
        br#"{"clinician":3}"#,
    );
    assert_eq!(handle(&mut store, &grant, 2026).status, 201);
    let (ok, _) = get(&mut store, "/patients/7", "3");
    assert_eq!(ok.status, 200);
    assert!(body(&ok).contains("Ada Quinlan"));
    let revoke = Request::new("DELETE", "/consents/3", &[("X-Patient", "7")], b"");
    assert_eq!(handle(&mut store, &revoke, 2026).status, 200);
    let (after, _) = get(&mut store, "/patients/7", "3");
    assert_eq!(after.status, 404);
}

#[test]
fn logs_carry_no_patient_data() {
    let mut store = Store::new();
    let admit = Request::new("POST", "/patients", &[("X-Admin", "1")], ADA.as_bytes());
    let mut lines = vec![log_line(&admit, &handle(&mut store, &admit, 2026))];
    let grant = Request::new(
        "POST",
        "/consents",
        &[("X-Patient", "7")],
        br#"{"clinician":3}"#,
    );
    lines.push(log_line(&grant, &handle(&mut store, &grant, 2026)));
    lines.push(get(&mut store, "/patients/7", "3").1);
    lines.push(get(&mut store, "/export", "3").1);
    let all = lines.join("\n");
    for secret in [
        "Ada",
        "Quinlan",
        "4401",
        "1931",
        "10027",
        "penicillin",
        "/patients/7",
    ] {
        assert!(!all.contains(secret), "log line leaks {secret}: {all}");
    }
}

#[test]
fn export_over_http_has_only_deidentified_fields() {
    let mut store = Store::new();
    admin_post(&mut store, ADA);
    let (resp, _) = get(&mut store, "/export", "3");
    assert_eq!(resp.status, 200);
    let rows: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
    assert_eq!(
        rows,
        serde_json::json!([{"age_band": 9, "zip3": 100, "diagnosis": 250}])
    );
}

#[test]
fn parses_a_raw_request() {
    let raw =
        b"POST /consents HTTP/1.1\r\nX-Patient: 7\r\nContent-Length: 15\r\n\r\n{\"clinician\":3}";
    let req = read_request(&raw[..]).unwrap();
    assert_eq!(req.method, "POST");
    assert_eq!(req.header("x-patient"), Some("7"));
    assert_eq!(req.body, br#"{"clinician":3}"#);
    let too_big = b"POST / HTTP/1.1\r\nContent-Length: 999999999\r\n\r\n";
    assert!(read_request(&too_big[..]).is_err());
}

#[test]
fn export_never_carries_more_than_three_zip_digits() {
    let mut store = Store::new();
    let long_zip = ADA
        .replace("\"zip\":10027", "\"zip\":1234567")
        .replace("\"id\":7", "\"id\":8");
    assert_eq!(
        admin_post(&mut store, &long_zip).status,
        400,
        "a seven-digit ZIP was admitted"
    );
    assert!(!store.admit_patient(health_core::Patient {
        id: 9,
        name: vec![],
        mrn: 1,
        birth_year: 1980,
        zip: 100_000,
        diagnosis: 1,
        notes: vec![],
        research_consent: true,
    }));
    admin_post(&mut store, ADA);
    let (resp, _) = get(&mut store, "/export", "3");
    let rows: serde_json::Value = serde_json::from_slice(&resp.body).unwrap();
    for r in rows.as_array().unwrap() {
        assert!(
            r["zip3"].as_u64().unwrap() <= 999,
            "export leaked a long ZIP: {r}"
        );
    }
}
