use health_core::{AuditEntry, AuditKind, ExportRow, Patient, Store, MAX_TEXT_BYTES};
use vibecheck_sim::Gen;

/// Ids are drawn from a small pool so operations meet each other, with the
/// extremes in it.
const IDS: [u64; 5] = [1, 2, 3, 0, u64::MAX];

#[derive(Clone, PartialEq, Eq)]
struct Rec {
    id: u64,
    name: Vec<u8>,
    mrn: u64,
    birth_year: u16,
    zip: u32,
    diagnosis: u32,
    notes: Vec<u8>,
    research: bool,
}

/// Text fields shown by length, so a failing input stays readable.
impl std::fmt::Debug for Rec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "patient {} (name {}B, notes {}B, mrn {}, born {}, zip {:05}, dx {}, research {})",
            self.id,
            self.name.len(),
            self.notes.len(),
            self.mrn,
            self.birth_year,
            self.zip,
            self.diagnosis,
            self.research
        )
    }
}

impl Rec {
    fn patient(&self) -> Patient {
        Patient {
            id: self.id,
            name: self.name.clone(),
            mrn: self.mrn,
            birth_year: self.birth_year,
            zip: self.zip,
            diagnosis: self.diagnosis,
            notes: self.notes.clone(),
            research_consent: self.research,
        }
    }

    fn of(p: &Patient) -> Rec {
        Rec {
            id: p.id,
            name: p.name.clone(),
            mrn: p.mrn,
            birth_year: p.birth_year,
            zip: p.zip,
            diagnosis: p.diagnosis,
            notes: p.notes.clone(),
            research: p.research_consent,
        }
    }
}

#[derive(Debug)]
enum Op {
    Admit(Rec),
    Grant(u64, u64),
    Revoke(u64, u64),
    Read(u64, u64),
    Export(u64, u16),
}

/// `(kind, actor, patient, granted)`, compared field by field.
type Entry = (u8, u64, u64, bool);

fn entry(e: &AuditEntry) -> Entry {
    let kind = match e.kind {
        AuditKind::Read => 0,
        AuditKind::Export => 1,
        AuditKind::ConsentGranted => 2,
        AuditKind::ConsentRevoked => 3,
    };
    (kind, e.actor, e.patient, e.granted)
}

/// What the claims' sentences say the store does.
#[derive(Default)]
struct Model {
    patients: Vec<Rec>,
    consents: Vec<(u64, u64)>,
    /// Consents that were on file once, to label reads right after a revoke.
    revoked: Vec<(u64, u64)>,
    audit: Vec<Entry>,
}

fn text(g: &mut Gen, what: &str) -> Vec<u8> {
    let len = if g.fault(&format!("oversized-{what}"), 30) {
        MAX_TEXT_BYTES + 1
    } else if g.bool(20) {
        g.label(&format!("edge:max-{what}"));
        MAX_TEXT_BYTES
    } else {
        g.usize_in(0, 12)
    };
    vec![b'x'; len]
}

fn gen_op(g: &mut Gen) -> Op {
    match g.u64_in(0, 9) {
        0 | 1 => Op::Admit(Rec {
            id: g.pick(&IDS),
            name: text(g, "name"),
            mrn: g.u64_in(0, u64::MAX),
            birth_year: g.pick(&[1900, 1930, 1934, 1935, 1980, 2000, 2026, 2030, 0, u16::MAX]),
            // Five-digit ZIP codes, including ones with leading zeros, and
            // now and then one too long, which admission must refuse.
            zip: if g.bool(100) {
                g.label("fault:zip-over-five-digits");
                g.pick(&[100_000, 123_456, u32::MAX])
            } else {
                g.pick(&[0, 2139, 10001, 99999, 94_105])
            },
            diagnosis: g.u64_in(0, u64::from(u32::MAX)) as u32,
            notes: text(g, "notes"),
            research: g.bool(500),
        }),
        2 | 3 => Op::Grant(g.pick(&IDS), g.pick(&IDS)),
        4 => Op::Revoke(g.pick(&IDS), g.pick(&IDS)),
        5..=7 => Op::Read(g.pick(&IDS), g.pick(&IDS)),
        _ => Op::Export(g.pick(&IDS), g.pick(&[0, 1934, 2024, 2026, u16::MAX])),
    }
}

/// Age in whole decades, 90 and over as 9, written from the sentence.
fn band(birth: u16, year: u16) -> u8 {
    let age = year.saturating_sub(birth);
    (age / 10).min(9) as u8
}

impl Model {
    fn admit(&mut self, g: &mut Gen, s: &mut Store, r: &Rec) -> Result<(), String> {
        let fits =
            r.name.len() <= MAX_TEXT_BYTES && r.notes.len() <= MAX_TEXT_BYTES && r.zip < 100_000;
        let dup = self.patients.iter().any(|p| p.id == r.id);
        if fits && dup {
            g.label("admit:duplicate-refused");
        }
        let want = fits && !dup;
        let got = s.admit_patient(r.patient());
        if got != want {
            return Err(format!(
                "admitting patient {} returned {got}, expected {want}",
                r.id
            ));
        }
        if want {
            self.patients.push(r.clone());
        }
        Ok(())
    }

    fn grant(&mut self, g: &mut Gen, s: &mut Store, p: u64, c: u64) -> Result<(), String> {
        if !self.patients.iter().any(|r| r.id == p) {
            g.label("grant:unknown-patient");
        }
        if self.consents.contains(&(p, c)) {
            g.label("grant:twice");
        } else {
            self.consents.push((p, c));
            self.audit.push((2, c, p, true));
        }
        if !s.grant_consent(p, c) {
            return Err(format!("granting consent of {p} for {c} was refused"));
        }
        Ok(())
    }

    fn revoke(&mut self, s: &mut Store, p: u64, c: u64) {
        if self.consents.contains(&(p, c)) {
            self.revoked.push((p, c));
        }
        self.consents.retain(|&x| x != (p, c));
        self.audit.push((3, c, p, true));
        s.revoke_consent(p, c);
    }

    fn read(&mut self, g: &mut Gen, s: &mut Store, c: u64, p: u64) -> Result<(), String> {
        let rec = self.patients.iter().find(|r| r.id == p).cloned();
        let allowed = self.consents.contains(&(p, c));
        let want = if allowed { rec } else { None };
        g.label(if want.is_some() {
            "read:granted"
        } else {
            "read:refused"
        });
        if want.is_none() && self.revoked.contains(&(p, c)) {
            g.label("read:refused-after-revoke");
        }
        self.audit.push((0, c, p, want.is_some()));
        let got = s.read_record(c, p).map(|r| Rec::of(&r));
        if got != want {
            return Err(format!(
                "clinician {c} reading patient {p} got {got:?}, expected {want:?}"
            ));
        }
        Ok(())
    }

    fn export(&mut self, g: &mut Gen, s: &mut Store, by: u64, year: u16) -> Result<(), String> {
        let want: Vec<(u8, u32, u32)> = self
            .patients
            .iter()
            .filter(|r| r.research)
            .map(|r| (band(r.birth_year, year), r.zip / 100, r.diagnosis))
            .collect();
        if want.iter().any(|w| w.0 == 9) {
            g.label("export:age-90-plus");
        }
        if !want.is_empty() {
            g.label("export:rows");
        }
        self.audit.push((1, by, 0, true));
        let got: Option<Vec<(u8, u32, u32)>> = s.export_research(by, year).map(|rows| {
            rows.iter()
                .map(|r: &ExportRow| (r.age_band, r.zip3, r.diagnosis))
                .collect()
        });
        if got.as_ref() != Some(&want) {
            return Err(format!(
                "export by {by} for {year} gave {got:?}, expected {want:?}"
            ));
        }
        Ok(())
    }

    fn apply(&mut self, g: &mut Gen, s: &mut Store, op: &Op) -> Result<(), String> {
        match op {
            Op::Admit(r) => self.admit(g, s, r),
            Op::Grant(p, c) => self.grant(g, s, *p, *c),
            Op::Revoke(p, c) => {
                self.revoke(s, *p, *c);
                Ok(())
            }
            Op::Read(c, p) => self.read(g, s, *c, *p),
            Op::Export(by, year) => self.export(g, s, *by, *year),
        }
    }

    /// The store's whole audit log must be the model's: same length, and
    /// every entry, earlier ones included, the same.
    fn check_audit(&self, s: &Store) -> Result<(), String> {
        if s.audit_len() != self.audit.len() {
            return Err(format!(
                "the audit log has {} entries, expected {}",
                s.audit_len(),
                self.audit.len()
            ));
        }
        for (i, want) in self.audit.iter().enumerate() {
            let got = s.audit_entry(i).map(|e| entry(&e));
            if got.as_ref() != Some(want) {
                return Err(format!("audit entry {i} is {got:?}, expected {want:?}"));
            }
        }
        Ok(())
    }
}

#[test]
fn prop_store_matches_its_claims() {
    vibecheck_sim::host::check("store-matches-model", |g| {
        let ops = g.vec(1, 60, gen_op);
        let mut model = Model::default();
        let mut store = Store::new();
        for (i, op) in ops.iter().enumerate() {
            g.note(format!("{i}: {op:?}"));
            model
                .apply(g, &mut store, op)
                .and_then(|()| model.check_audit(&store))
                .map_err(|e| format!("claim violated after step {i} ({op:?}): {e}"))?;
        }
        Ok(())
    });
}
