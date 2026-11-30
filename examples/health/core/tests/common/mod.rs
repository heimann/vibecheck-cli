//! Shared by the witness tests. Written from the claims' sentences in
//! examples/health/claims.toml, never from the Verus definitions in
//! src/lib.rs, so a flaw in a definition does not carry over into the
//! test (contract 8: a proof needs a second, independent witness).
#![allow(dead_code)]

use health_core::Patient;

pub const SEQUENCES: u64 = 2000;
pub const STEPS: usize = 60;

/// xorshift64*: deterministic, so a failure names its sequence.
pub struct Rng(u64);

impl Rng {
    pub fn new(seq: u64) -> Rng {
        Rng(seq.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    pub fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    pub fn coin(&mut self) -> bool {
        self.next() & 1 == 1
    }
}

/// A random patient. ZIP codes are usually real five-digit ones, but a
/// fifth of them are any number at all, as a careless caller might send.
pub fn patient(rng: &mut Rng, id: u64) -> Patient {
    let zip = if rng.below(5) == 0 {
        rng.next() as u32
    } else {
        rng.below(100_000) as u32
    };
    Patient {
        id,
        name: format!("Patient {}", rng.below(1000)).into_bytes(),
        mrn: 100_000 + rng.below(900_000),
        birth_year: 1900 + rng.below(140) as u16,
        zip,
        diagnosis: rng.below(1000) as u32,
        notes: format!("note {}", rng.below(1000)).into_bytes(),
        research_consent: rng.coin(),
    }
}

/// What the test remembers about an admitted patient.
#[derive(Clone)]
pub struct Kept {
    pub id: u64,
    pub name: Vec<u8>,
    pub mrn: u64,
    pub birth_year: u16,
    pub zip: u32,
    pub diagnosis: u32,
    pub notes: Vec<u8>,
    pub research_consent: bool,
}

pub fn keep(p: &Patient) -> Kept {
    Kept {
        id: p.id,
        name: p.name.clone(),
        mrn: p.mrn,
        birth_year: p.birth_year,
        zip: p.zip,
        diagnosis: p.diagnosis,
        notes: p.notes.clone(),
        research_consent: p.research_consent,
    }
}

pub fn same(k: &Kept, p: &Patient) -> bool {
    k.id == p.id
        && k.name == p.name
        && k.mrn == p.mrn
        && k.birth_year == p.birth_year
        && k.zip == p.zip
        && k.diagnosis == p.diagnosis
        && k.notes == p.notes
        && k.research_consent == p.research_consent
}
