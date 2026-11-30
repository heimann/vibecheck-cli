//! Witness for claim `read-needs-consent`, independent of the proof: a plain
//! model of who has consented, checked against the store after every step.
mod common;

use std::collections::BTreeSet;

use common::{keep, patient, same, Kept, Rng, SEQUENCES, STEPS};
use health_core::Store;

#[test]
fn a_record_goes_out_only_while_that_consent_is_on_file() {
    for seq in 0..SEQUENCES {
        let mut rng = Rng::new(seq);
        let mut store = Store::new();
        let mut admitted: Vec<Kept> = Vec::new();
        let mut consents: BTreeSet<(u64, u64)> = BTreeSet::new();
        for step in 0..STEPS {
            let pid = 1 + rng.below(6);
            let cid = 100 + rng.below(4);
            match rng.below(4) {
                0 => {
                    let p = patient(&mut rng, pid);
                    let k = keep(&p);
                    if store.admit_patient(p) {
                        assert!(
                            admitted.iter().all(|a| a.id != pid),
                            "seq {seq} step {step}: id {pid} admitted twice"
                        );
                        admitted.push(k);
                    }
                }
                1 => {
                    if store.grant_consent(pid, cid) {
                        consents.insert((pid, cid));
                    }
                }
                2 => {
                    store.revoke_consent(pid, cid);
                    consents.remove(&(pid, cid));
                }
                _ => {
                    let got = store.read_record(cid, pid);
                    let on_file = consents.contains(&(pid, cid));
                    let exists = admitted.iter().find(|a| a.id == pid);
                    match (&got, on_file, exists) {
                        (Some(p), true, Some(k)) => {
                            assert!(same(k, p), "seq {seq} step {step}: read returned a different record")
                        }
                        (None, true, Some(_)) => {} // the audit log could be full; never here, but allowed
                        (None, _, _) => {}
                        (Some(_), _, _) => panic!(
                            "seq {seq} step {step}: clinician {cid} read patient {pid} without consent on file \
                             (consent on file: {on_file}, patient exists: {})",
                            exists.is_some()
                        ),
                    }
                    if on_file && exists.is_some() {
                        assert!(
                            got.is_some(),
                            "seq {seq} step {step}: a consented read was refused"
                        );
                    }
                }
            }
        }
    }
}
