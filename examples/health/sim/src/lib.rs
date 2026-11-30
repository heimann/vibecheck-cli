//! A model-based simulation of `health_core::Store`, run by `vibecheck-sim`.
//!
//! Each case is a random sequence of up to 60 operations: admitting patients
//! (some with oversized text, duplicate ids, or extreme ids), granting and
//! revoking consent (some for patients who do not exist, some twice), reads
//! by clinicians with and without consent, and research exports for any year.
//! A plain model, written from the claims' sentences rather than from the
//! code, predicts every answer. After each operation the store must agree
//! with the model, and the audit log must be the model's log exactly: earlier
//! entries unchanged, one new entry where the sentence says one is written.
//!
//! The proofs show the code meets its Verus spec. This checks, on running
//! code, that the spec and the sentences say the same thing.
#![forbid(unsafe_code)]

#[cfg(test)]
mod model;
