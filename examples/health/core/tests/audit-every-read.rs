//! Witness for claim `audit-every-read`, independent of the proof: after
//! every step the old audit log is still there unchanged, and anything
//! handed out came with its audit entry.
mod common;

use common::{patient, Rng, SEQUENCES, STEPS};
use health_core::{AuditEntry, AuditKind, Store};

fn log_of(store: &Store) -> Vec<AuditEntry> {
    (0..store.audit_len())
        .filter_map(|i| store.audit_entry(i))
        .collect()
}

#[test]
fn everything_handed_out_is_audited_and_the_log_only_grows() {
    for seq in 0..SEQUENCES {
        let mut rng = Rng::new(seq);
        let mut store = Store::new();
        for step in 0..STEPS {
            let before = log_of(&store);
            let pid = 1 + rng.below(6);
            let cid = 100 + rng.below(4);
            let handed_out = match rng.below(5) {
                0 => {
                    store.admit_patient(patient(&mut rng, pid));
                    None
                }
                1 => {
                    store.grant_consent(pid, cid);
                    None
                }
                2 => {
                    store.revoke_consent(pid, cid);
                    None
                }
                3 => store
                    .read_record(cid, pid)
                    .map(|_| (AuditKind::Read, cid, pid)),
                _ => store
                    .export_research(cid, 2026)
                    .map(|_| (AuditKind::Export, cid, 0)),
            };
            let after = log_of(&store);
            assert!(
                after.len() >= before.len() && after[..before.len()] == before[..],
                "seq {seq} step {step}: the audit log was edited or shortened"
            );
            if let Some((kind, actor, patient)) = handed_out {
                let want = AuditEntry {
                    kind,
                    actor,
                    patient,
                    granted: true,
                };
                assert!(
                    after.len() == before.len() + 1 && after[before.len()] == want,
                    "seq {seq} step {step}: data was handed out without its audit entry"
                );
            }
        }
    }
}
