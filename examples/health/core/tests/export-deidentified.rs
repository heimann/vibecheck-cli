//! Witness for claim `export-deidentified`, independent of the proof. The
//! expected rows come from the sentence: the age in whole decades with 90
//! and over grouped, and the first three of the ZIP code's five digits,
//! read from its written-out digits, not computed by division.
mod common;

use common::{keep, patient, Kept, Rng, SEQUENCES};
use health_core::Store;

const YEAR: u16 = 2026;

fn expected(k: &Kept) -> (u8, u32, u32) {
    let age = YEAR.saturating_sub(k.birth_year);
    let band = (age / 10).min(9) as u8;
    let digits = format!("{:05}", k.zip);
    assert_eq!(
        digits.len(),
        5,
        "an admitted patient has a ZIP code of {} digits",
        digits.len()
    );
    let zip3: u32 = digits[..3].parse().unwrap_or(u32::MAX);
    (band, zip3, k.diagnosis)
}

#[test]
fn export_holds_only_consenting_patients_and_only_deidentified_fields() {
    for seq in 0..SEQUENCES {
        let mut rng = Rng::new(seq);
        let mut store = Store::new();
        let mut admitted: Vec<Kept> = Vec::new();
        for id in 0..(1 + rng.below(12)) {
            let p = patient(&mut rng, id);
            let k = keep(&p);
            if store.admit_patient(p) {
                admitted.push(k);
            }
        }
        let rows = store.export_research(7, YEAR).unwrap_or_default();
        let want: Vec<(u8, u32, u32)> = admitted
            .iter()
            .filter(|k| k.research_consent)
            .map(expected)
            .collect();
        let got: Vec<(u8, u32, u32)> = rows
            .iter()
            .map(|r| (r.age_band, r.zip3, r.diagnosis))
            .collect();
        for (band, zip3, _) in &got {
            assert!(
                *zip3 <= 999,
                "seq {seq}: an export row carries {zip3}, more than three ZIP digits"
            );
            assert!(
                *band <= 9,
                "seq {seq}: an export row carries age band {band}"
            );
        }
        assert_eq!(
            got, want,
            "seq {seq}: the export is not one de-identified row per consenting patient"
        );
    }
}
