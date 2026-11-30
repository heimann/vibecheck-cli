//! The records store of the sample health service, proved with Verus.
//!
//! Every way to reach patient data goes through [`Store`], whose fields are
//! private to this crate, so the Rust compiler stops any other crate from
//! touching the data except through the functions below. Each of those
//! functions carries a Verus `ensures` clause, and `scripts/verus-verify.sh
//! examples/health/core` proves the code meets it. `cargo build` compiles
//! the same functions: the `verus!` macro erases the spec and proof parts.
//!
//! What is proved, in plain words:
//! - a clinician gets a patient's record only while that patient's consent
//!   for that clinician is on file (`read_record`);
//! - every record handed out has an audit entry written first, and the audit
//!   log only ever grows (`read_record`, `export_research`, and every other
//!   function that changes the store);
//! - a revoked consent stops the next read (`revoke_consent`);
//! - the research export holds only patients who agreed to research, and
//!   each row is exactly `deidentify` of one of them: no name, record number,
//!   notes, exact birth year, or full ZIP code (`export_research`).
#![forbid(unsafe_code)]

use vstd::prelude::*;

verus! {

/// Bounds (TigerStyle): a full store refuses more, it never drops anything.
pub const MAX_PATIENTS: usize = 100_000;
pub const MAX_CONSENTS: usize = 1_000_000;
pub const MAX_AUDIT: usize = 10_000_000;
pub const MAX_TEXT_BYTES: usize = 64 * 1024;
/// ZIP codes have five digits; the store refuses anything larger.
pub const MAX_ZIP: u32 = 99_999;

/// One patient's full record. Name, record number (`mrn`), birth year, full
/// ZIP code and notes identify the patient; diagnosis code alone does not.
pub struct Patient {
    pub id: u64,
    pub name: Vec<u8>,
    pub mrn: u64,
    pub birth_year: u16,
    pub zip: u32,
    pub diagnosis: u32,
    pub notes: Vec<u8>,
    pub research_consent: bool,
}

impl Patient {
    pub fn copy(&self) -> (out: Patient)
        ensures
            same_patient(out, *self),
    {
        Patient {
            id: self.id,
            name: copy_bytes(&self.name),
            mrn: self.mrn,
            birth_year: self.birth_year,
            zip: self.zip,
            diagnosis: self.diagnosis,
            notes: copy_bytes(&self.notes),
            research_consent: self.research_consent,
        }
    }
}

fn copy_bytes(v: &[u8]) -> (out: Vec<u8>)
    ensures
        out@ == v@,
{
    let mut out: Vec<u8> = Vec::new();
    let mut i: usize = 0;
    while i < v.len()
        invariant
            i <= v@.len(),
            out@ == v@.subrange(0, i as int),
        decreases v@.len() - i,
    {
        out.push(v[i]);
        assert(out@ =~= v@.subrange(0, i + 1));
        i += 1;
    }
    assert(out@ =~= v@);
    out
}

/// Two records hold the same facts (`Vec` equality compares contents here).
pub open spec fn same_patient(a: Patient, b: Patient) -> bool {
    a.id == b.id && a.name@ == b.name@ && a.mrn == b.mrn && a.birth_year == b.birth_year
        && a.zip == b.zip && a.diagnosis == b.diagnosis && a.notes@ == b.notes@
        && a.research_consent == b.research_consent
}

/// A patient's permission for one clinician to read their record.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Consent {
    pub patient: u64,
    pub clinician: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AuditKind {
    Read,
    Export,
    ConsentGranted,
    ConsentRevoked,
}

/// One line of the audit log. `granted` says whether data was handed out
/// (reads and exports) or the consent change took effect.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct AuditEntry {
    pub kind: AuditKind,
    /// The clinician, or the export's requester.
    pub actor: u64,
    /// The patient, or 0 for an export.
    pub patient: u64,
    pub granted: bool,
}

/// One row of the research export. It has no field for a name, record
/// number, notes, exact birth year or full ZIP code.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ExportRow {
    /// Age in whole decades (0 = 0-9 years ... 8 = 80-89); 9 means 90 or
    /// older, so the oldest patients are not singled out.
    pub age_band: u8,
    /// First three digits of the ZIP code.
    pub zip3: u32,
    pub diagnosis: u32,
}

pub struct Store {
    patients: Vec<Patient>,
    consents: Vec<Consent>,
    audit: Vec<AuditEntry>,
}

// ---------------------------------------------------------------------------
// The rules, as spec functions. These are what the proofs are about.
// ---------------------------------------------------------------------------

/// The patient has given this clinician consent.
pub open spec fn consented(consents: Seq<Consent>, patient: u64, clinician: u64) -> bool {
    exists|i: int| 0 <= i < consents.len() && #[trigger] consents[i] == Consent { patient, clinician }
}

/// The age band of someone born in `birth_year`, as of `year`.
pub open spec fn age_band(birth_year: u16, year: u16) -> u8 {
    if birth_year >= year {
        0u8
    } else if (year - birth_year) / 10 >= 9 {
        9u8
    } else {
        ((year - birth_year) / 10) as u8
    }
}

/// The only patient facts the export may carry.
pub open spec fn deidentify(p: Patient, year: u16) -> ExportRow {
    ExportRow { age_band: age_band(p.birth_year, year), zip3: p.zip / 100, diagnosis: p.diagnosis }
}

/// The export of the first `patients.len()` patients: one row for each who
/// agreed to research and has a five-digit ZIP code, in order, and nothing
/// else. (Admission refuses longer ZIPs, so none should exist; a record with
/// one is left out rather than exported with more than three ZIP digits.)
pub open spec fn export_of(patients: Seq<Patient>, year: u16) -> Seq<ExportRow>
    decreases patients.len(),
{
    if patients.len() == 0 {
        Seq::empty()
    } else {
        let rest = export_of(patients.drop_last(), year);
        if patients.last().research_consent && patients.last().zip <= MAX_ZIP {
            rest.push(deidentify(patients.last(), year))
        } else {
            rest
        }
    }
}

/// The audit log only grows: everything that was in it is still there, in order.
pub open spec fn extends(old_log: Seq<AuditEntry>, new_log: Seq<AuditEntry>) -> bool {
    old_log.len() <= new_log.len() && new_log.subrange(0, old_log.len() as int) == old_log
}

/// The index of the first patient with this id, if any.
pub open spec fn finds(patients: Seq<Patient>, id: u64, at: Option<usize>) -> bool {
    match at {
        Some(j) => j < patients.len() && patients[j as int].id == id
            && forall|k: int| 0 <= k < j ==> (#[trigger] patients[k]).id != id,
        None => forall|k: int| 0 <= k < patients.len() ==> (#[trigger] patients[k]).id != id,
    }
}

impl Store {
    pub closed spec fn patients_view(&self) -> Seq<Patient> {
        self.patients@
    }

    pub closed spec fn consents_view(&self) -> Seq<Consent> {
        self.consents@
    }

    pub closed spec fn audit_view(&self) -> Seq<AuditEntry> {
        self.audit@
    }

    pub fn new() -> (s: Store)
        ensures
            s.patients_view().len() == 0,
            s.consents_view().len() == 0,
            s.audit_view().len() == 0,
    {
        Store { patients: Vec::new(), consents: Vec::new(), audit: Vec::new() }
    }

    /// Adds a patient unless the id is taken or the store is full.
    pub fn admit_patient(&mut self, p: Patient) -> (added: bool)
        ensures
            final(self).consents_view() == old(self).consents_view(),
            final(self).audit_view() == old(self).audit_view(),
            added ==> final(self).patients_view() == old(self).patients_view().push(p),
            p.zip > MAX_ZIP ==> !added,
            !added ==> final(self).patients_view() == old(self).patients_view(),
    {
        if self.patients.len() >= MAX_PATIENTS || p.name.len() > MAX_TEXT_BYTES
            || p.notes.len() > MAX_TEXT_BYTES || p.zip > MAX_ZIP
        {
            return false;
        }
        match self.find(p.id) {
            Some(_) => false,
            None => {
                self.patients.push(p);
                true
            },
        }
    }

    /// Whether a patient with this id is on file. Hands out no data.
    pub fn has_patient(&self, id: u64) -> (found: bool)
        ensures
            found == (exists|k: int| 0 <= k < self.patients_view().len()
                && (#[trigger] self.patients_view()[k]).id == id),
    {
        match self.find(id) {
            Some(_j) => {
                assert(self.patients_view()[_j as int].id == id);
                true
            },
            None => {
                assert(forall|k: int| 0 <= k < self.patients_view().len()
                    ==> (#[trigger] self.patients_view()[k]).id != id);
                false
            },
        }
    }

    fn find(&self, id: u64) -> (at: Option<usize>)
        ensures
            finds(self.patients@, id, at),
    {
        let mut i: usize = 0;
        while i < self.patients.len()
            invariant
                i <= self.patients@.len(),
                forall|k: int| 0 <= k < i ==> (#[trigger] self.patients@[k]).id != id,
            decreases self.patients@.len() - i,
        {
            if self.patients[i].id == id {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    fn consent_index(&self, patient: u64, clinician: u64) -> (at: Option<usize>)
        ensures
            match at {
                Some(j) => j < self.consents@.len()
                    && self.consents@[j as int] == (Consent { patient, clinician }),
                None => !consented(self.consents@, patient, clinician),
            },
    {
        let mut i: usize = 0;
        while i < self.consents.len()
            invariant
                i <= self.consents@.len(),
                forall|k: int| 0 <= k < i ==> (#[trigger] self.consents@[k]) != (Consent { patient, clinician }),
            decreases self.consents@.len() - i,
        {
            let c = self.consents[i];
            if c.patient == patient && c.clinician == clinician {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    fn log(&mut self, e: AuditEntry) -> (written: bool)
        ensures
            final(self).patients@ == old(self).patients@,
            final(self).consents@ == old(self).consents@,
            written ==> final(self).audit@ == old(self).audit@.push(e),
            !written ==> final(self).audit@ == old(self).audit@,
    {
        if self.audit.len() >= MAX_AUDIT {
            return false;
        }
        self.audit.push(e);
        true
    }

    /// The patient `patient` lets clinician `clinician` read their record.
    /// The caller has already checked that the request comes from `patient`.
    pub fn grant_consent(&mut self, patient: u64, clinician: u64) -> (ok: bool)
        ensures
            final(self).patients_view() == old(self).patients_view(),
            extends(old(self).audit_view(), final(self).audit_view()),
            ok ==> consented(final(self).consents_view(), patient, clinician),
            // Nothing else changes: no other patient's consent appears.
            forall|p: u64, c: u64| (p != patient || c != clinician) ==>
                (#[trigger] consented(final(self).consents_view(), p, c) == consented(old(self).consents_view(), p, c)),
    {
        if self.consent_index(patient, clinician).is_some() {
            assert(self.audit@.subrange(0, self.audit@.len() as int) =~= self.audit@);
            return true;
        }
        if self.consents.len() >= MAX_CONSENTS {
            assert(self.audit@.subrange(0, self.audit@.len() as int) =~= self.audit@);
            return false;
        }
        let ghost before = self.consents@;
        if !self.log(AuditEntry { kind: AuditKind::ConsentGranted, actor: clinician, patient, granted: true }) {
            assert(self.audit@.subrange(0, self.audit@.len() as int) =~= self.audit@);
            return false;
        }
        assert(self.audit@.subrange(0, old(self).audit@.len() as int) =~= old(self).audit@);
        self.consents.push(Consent { patient, clinician });
        assert(self.consents@[before.len() as int] == Consent { patient, clinician });
        assert forall|p: u64, c: u64| (p != patient || c != clinician) implies
            (#[trigger] consented(self.consents@, p, c) == consented(before, p, c)) by {
            if consented(self.consents@, p, c) {
                let i = choose|i: int| 0 <= i < self.consents@.len() && #[trigger] self.consents@[i] == Consent { patient: p, clinician: c };
                assert(i < before.len());
                assert(before[i] == self.consents@[i]);
            }
            if consented(before, p, c) {
                let i = choose|i: int| 0 <= i < before.len() && #[trigger] before[i] == Consent { patient: p, clinician: c };
                assert(self.consents@[i] == before[i]);
            }
        }
        true
    }

    /// The patient withdraws a consent. From the moment this returns, the
    /// clinician cannot read the record (`read_record` checks consent then).
    pub fn revoke_consent(&mut self, patient: u64, clinician: u64)
        ensures
            final(self).patients_view() == old(self).patients_view(),
            extends(old(self).audit_view(), final(self).audit_view()),
            !consented(final(self).consents_view(), patient, clinician),
            forall|p: u64, c: u64| #[trigger] consented(final(self).consents_view(), p, c) ==>
                consented(old(self).consents_view(), p, c),
    {
        let ghost original = self.consents@;
        let mut kept: Vec<Consent> = Vec::new();
        let mut i: usize = 0;
        while i < self.consents.len()
            invariant
                i <= self.consents@.len(),
                self.consents@ == original,
                forall|k: int| 0 <= k < kept@.len() ==> (#[trigger] kept@[k]) != (Consent { patient, clinician }),
                forall|k: int| 0 <= k < kept@.len() ==> consented(original, (#[trigger] kept@[k]).patient, kept@[k].clinician)
                    && kept@[k] == (Consent { patient: kept@[k].patient, clinician: kept@[k].clinician }),
            decreases self.consents@.len() - i,
        {
            let c = self.consents[i];
            if !(c.patient == patient && c.clinician == clinician) {
                assert(original[i as int] == c);
                kept.push(c);
            }
            i += 1;
        }
        self.consents = kept;
        assert forall|p: u64, c: u64| #[trigger] consented(self.consents@, p, c) implies
            consented(original, p, c) by {
            let k = choose|k: int| 0 <= k < self.consents@.len() && #[trigger] self.consents@[k] == Consent { patient: p, clinician: c };
            assert(consented(original, self.consents@[k].patient, self.consents@[k].clinician));
        }
        let ghost mid = self.audit@;
        let _ = self.log(AuditEntry { kind: AuditKind::ConsentRevoked, actor: clinician, patient, granted: true });
        assert(self.audit@.subrange(0, mid.len() as int) =~= mid);
    }

    /// A clinician asks for a patient's record. They get it only if the
    /// patient's consent for them is on file, and only after an audit entry
    /// saying so has been written. Every request is logged, refused or not,
    /// unless the audit log is full; then nothing is handed out.
    pub fn read_record(&mut self, clinician: u64, patient: u64) -> (out: Option<Patient>)
        ensures
            final(self).patients_view() == old(self).patients_view(),
            final(self).consents_view() == old(self).consents_view(),
            out.is_some() ==> consented(old(self).consents_view(), patient, clinician),
            out.is_some() ==> final(self).audit_view() == old(self).audit_view().push(
                AuditEntry { kind: AuditKind::Read, actor: clinician, patient, granted: true }),
            out.is_some() ==> out.unwrap().id == patient
                && exists|k: int| 0 <= k < old(self).patients_view().len()
                    && same_patient(#[trigger] old(self).patients_view()[k], out.unwrap()),
            out.is_none() ==> (final(self).audit_view() == old(self).audit_view().push(
                AuditEntry { kind: AuditKind::Read, actor: clinician, patient, granted: false })
                || final(self).audit_view() == old(self).audit_view()),
    {
        let allowed = self.consent_index(patient, clinician).is_some();
        let at = if allowed { self.find(patient) } else { None };
        match at {
            Some(j) => {
                if !self.log(AuditEntry { kind: AuditKind::Read, actor: clinician, patient, granted: true }) {
                    return None;
                }
                let p = self.patients[j].copy();
                assert(self.patients_view()[j as int] == self.patients@[j as int]);
                assert(same_patient(old(self).patients_view()[j as int], p));
                Some(p)
            },
            None => {
                let _ = self.log(AuditEntry { kind: AuditKind::Read, actor: clinician, patient, granted: false });
                None
            },
        }
    }

    /// The de-identified research export, as of calendar year `year`. One
    /// audit entry is written before any row is returned.
    pub fn export_research(&mut self, requester: u64, year: u16) -> (out: Option<Vec<ExportRow>>)
        ensures
            final(self).patients_view() == old(self).patients_view(),
            final(self).consents_view() == old(self).consents_view(),
            out.is_some() ==> out.unwrap()@ == export_of(old(self).patients_view(), year),
            out.is_some() ==> forall|k: int| 0 <= k < out.unwrap()@.len()
                ==> (#[trigger] out.unwrap()@[k]).zip3 <= MAX_ZIP / 100,
            out.is_some() ==> final(self).audit_view() == old(self).audit_view().push(
                AuditEntry { kind: AuditKind::Export, actor: requester, patient: 0, granted: true }),
            out.is_none() ==> final(self).audit_view() == old(self).audit_view(),
    {
        if !self.log(AuditEntry { kind: AuditKind::Export, actor: requester, patient: 0, granted: true }) {
            return None;
        }
        let mut rows: Vec<ExportRow> = Vec::new();
        let mut i: usize = 0;
        while i < self.patients.len()
            invariant
                i <= self.patients@.len(),
                rows@ == export_of(self.patients@.subrange(0, i as int), year),
                forall|k: int| 0 <= k < rows@.len() ==> (#[trigger] rows@[k]).zip3 <= MAX_ZIP / 100,
            decreases self.patients@.len() - i,
        {
            let ghost prefix = self.patients@.subrange(0, i as int);
            let ghost next = self.patients@.subrange(0, i + 1);
            assert(next.drop_last() =~= prefix);
            assert(next.last() == self.patients@[i as int]);
            let p = &self.patients[i];
            if p.research_consent && p.zip <= MAX_ZIP {
                rows.push(deidentify_row(p, year));
            }
            i += 1;
        }
        assert(self.patients@.subrange(0, self.patients@.len() as int) =~= self.patients@);
        Some(rows)
    }

    /// The audit log, oldest first. Hands out no patient data beyond ids.
    pub fn audit_len(&self) -> (n: usize)
        ensures
            n == self.audit_view().len(),
    {
        self.audit.len()
    }

    pub fn audit_entry(&self, i: usize) -> (e: Option<AuditEntry>)
        ensures
            i < self.audit_view().len() ==> e == Some(self.audit_view()[i as int]),
            i >= self.audit_view().len() ==> e.is_none(),
    {
        if i < self.audit.len() {
            Some(self.audit[i])
        } else {
            None
        }
    }
}

fn deidentify_row(p: &Patient, year: u16) -> (row: ExportRow)
    ensures
        row == deidentify(*p, year),
{
    let band: u8 = if p.birth_year >= year {
        0
    } else if (year - p.birth_year) / 10 >= 9 {
        9
    } else {
        ((year - p.birth_year) / 10) as u8
    };
    ExportRow { age_band: band, zip3: p.zip / 100, diagnosis: p.diagnosis }
}

} // verus!

impl Default for Store {
    fn default() -> Self {
        Store::new()
    }
}
