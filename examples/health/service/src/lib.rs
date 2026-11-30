//! The sample health service's HTTP layer: it parses a request, works out
//! who is asking from its headers, and calls the proved store in
//! `health-core`. It never sees the store's fields (they are private to that
//! crate), so every read, consent change and export goes through a proved
//! function.
//!
//! Authentication is a stand-in: callers name themselves in the
//! `X-Clinician`, `X-Patient` or `X-Admin` header. A real deployment would
//! put a verified identity there; nothing here proves who the caller is.
#![forbid(unsafe_code)]

pub mod http;

use health_core::{AuditKind, ExportRow, Patient, Store};
use serde::{Deserialize, Serialize};

use crate::http::{Request, Response};

pub const MAX_NAME_BYTES: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewPatient {
    id: u64,
    name: String,
    mrn: u64,
    birth_year: u16,
    zip: u32,
    diagnosis: u32,
    notes: String,
    research_consent: bool,
}

#[derive(Serialize)]
struct PatientOut {
    id: u64,
    name: String,
    mrn: u64,
    birth_year: u16,
    zip: u32,
    diagnosis: u32,
    notes: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConsentIn {
    clinician: u64,
}

#[derive(Serialize)]
struct RowOut {
    age_band: u8,
    zip3: u32,
    diagnosis: u32,
}

#[derive(Serialize)]
struct AuditOut {
    kind: &'static str,
    actor: u64,
    patient: u64,
    granted: bool,
}

/// What the service writes to its log for one request: method, route
/// shape, caller and status. Never a body, a name, or a path's patient id.
pub fn log_line(req: &Request, resp: &Response) -> String {
    let route = route_shape(&req.path);
    let who = caller(req)
        .map(|c| c.describe())
        .unwrap_or_else(|| "anonymous".to_string());
    format!("{} {} {} -> {}", req.method, route, who, resp.status)
}

fn route_shape(path: &str) -> &'static str {
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match parts.as_slice() {
        ["patients"] => "/patients",
        ["patients", _] => "/patients/:id",
        ["consents"] => "/consents",
        ["consents", _] => "/consents/:clinician",
        ["export"] => "/export",
        ["audit"] => "/audit",
        _ => "/other",
    }
}

#[derive(Clone, Copy)]
enum Caller {
    Admin,
    Clinician(u64),
    Patient(u64),
}

impl Caller {
    fn describe(self) -> String {
        match self {
            Caller::Admin => "admin".into(),
            Caller::Clinician(id) => format!("clinician:{id}"),
            Caller::Patient(id) => format!("patient:{id}"),
        }
    }
}

fn caller(req: &Request) -> Option<Caller> {
    if req.header("x-admin") == Some("1") {
        return Some(Caller::Admin);
    }
    if let Some(id) = req.header("x-clinician").and_then(|v| v.parse().ok()) {
        return Some(Caller::Clinician(id));
    }
    req.header("x-patient")
        .and_then(|v| v.parse().ok())
        .map(Caller::Patient)
}

/// Handles one request against the store.
pub fn handle(store: &mut Store, req: &Request, year: u16) -> Response {
    let parts: Vec<&str> = req.path.trim_start_matches('/').split('/').collect();
    let who = caller(req);
    match (req.method.as_str(), parts.as_slice(), who) {
        ("POST", ["patients"], Some(Caller::Admin)) => admit(store, &req.body),
        ("GET", ["patients", id], Some(Caller::Clinician(c))) => read(store, c, id),
        ("POST", ["consents"], Some(Caller::Patient(p))) => grant(store, p, &req.body),
        ("DELETE", ["consents", c], Some(Caller::Patient(p))) => revoke(store, p, c),
        ("GET", ["export"], Some(Caller::Clinician(c))) => export(store, c, year),
        ("GET", ["audit"], Some(Caller::Admin)) => audit(store),
        (_, _, None) => {
            Response::text(401, "who is asking? send X-Clinician, X-Patient or X-Admin")
        }
        _ => Response::text(404, "not found"),
    }
}

fn admit(store: &mut Store, body: &[u8]) -> Response {
    let Ok(p) = serde_json::from_slice::<NewPatient>(body) else {
        return Response::text(400, "bad patient");
    };
    if p.name.len() > MAX_NAME_BYTES || p.notes.len() > health_core::MAX_TEXT_BYTES {
        return Response::text(400, "too long");
    }
    if p.zip > health_core::MAX_ZIP {
        return Response::text(400, "ZIP code must have at most five digits");
    }
    let added = store.admit_patient(Patient {
        id: p.id,
        name: p.name.into_bytes(),
        mrn: p.mrn,
        birth_year: p.birth_year,
        zip: p.zip,
        diagnosis: p.diagnosis,
        notes: p.notes.into_bytes(),
        research_consent: p.research_consent,
    });
    if added {
        Response::text(201, "admitted")
    } else {
        Response::text(409, "not admitted")
    }
}

/// A refused read and a missing patient get the same answer, so a clinician
/// without consent cannot learn whether someone is a patient here.
fn read(store: &mut Store, clinician: u64, id: &str) -> Response {
    let Ok(patient) = id.parse::<u64>() else {
        return Response::text(404, "not found");
    };
    match store.read_record(clinician, patient) {
        Some(p) => Response::json(
            200,
            &PatientOut {
                id: p.id,
                name: String::from_utf8_lossy(&p.name).into_owned(),
                mrn: p.mrn,
                birth_year: p.birth_year,
                zip: p.zip,
                diagnosis: p.diagnosis,
                notes: String::from_utf8_lossy(&p.notes).into_owned(),
            },
        ),
        None => Response::text(404, "not found"),
    }
}

fn grant(store: &mut Store, patient: u64, body: &[u8]) -> Response {
    let Ok(c) = serde_json::from_slice::<ConsentIn>(body) else {
        return Response::text(400, "bad consent");
    };
    if !store.has_patient(patient) {
        return Response::text(404, "not found");
    }
    if store.grant_consent(patient, c.clinician) {
        Response::text(201, "granted")
    } else {
        Response::text(503, "consent store full")
    }
}

fn revoke(store: &mut Store, patient: u64, clinician: &str) -> Response {
    let Ok(c) = clinician.parse::<u64>() else {
        return Response::text(404, "not found");
    };
    store.revoke_consent(patient, c);
    Response::text(200, "revoked")
}

fn export(store: &mut Store, requester: u64, year: u16) -> Response {
    match store.export_research(requester, year) {
        Some(rows) => {
            let out: Vec<RowOut> = rows.iter().map(row_out).collect();
            Response::json(200, &out)
        }
        None => Response::text(503, "audit log full"),
    }
}

fn row_out(r: &ExportRow) -> RowOut {
    RowOut {
        age_band: r.age_band,
        zip3: r.zip3,
        diagnosis: r.diagnosis,
    }
}

fn audit(store: &Store) -> Response {
    let mut out = Vec::with_capacity(store.audit_len());
    for i in 0..store.audit_len() {
        if let Some(e) = store.audit_entry(i) {
            out.push(AuditOut {
                kind: match e.kind {
                    AuditKind::Read => "read",
                    AuditKind::Export => "export",
                    AuditKind::ConsentGranted => "consent-granted",
                    AuditKind::ConsentRevoked => "consent-revoked",
                },
                actor: e.actor,
                patient: e.patient,
                granted: e.granted,
            });
        }
    }
    Response::json(200, &out)
}
