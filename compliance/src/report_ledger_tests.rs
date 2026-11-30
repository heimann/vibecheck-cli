//! The report's "does not show" section says, from each counted run's own
//! receipt, which runs a pinned ledger re-ran and what it found, which it
//! only countersigned, and which rest on the agent's signature alone.

use std::collections::BTreeMap;

use vibecheck_core::keys::{Signer, Trust};
use vibecheck_core::receipt::Receipt;
use vibecheck_core::validate::parse_strict;

use super::limits_section;
use crate::collect::{Checked, CommitEvidence, Evidence, Status};
use crate::git::CommitInfo;
use crate::pack::PackInput;

const BUNDLE: &[u8] =
    include_bytes!("../../crates/vibecheck-core/testdata/receipt/rerun-agrees.json");

fn claim(ok: bool, what: &str) {
    assert!(ok, "CLAIM-FAILED: {what}");
}

/// A counted run named `sha`, with a receipt from a pinned ledger
/// (`Some(None)`: countersigned only; `Some(Some(o))`: re-run with outcome
/// `o`) or from an unpinned one (`None`).
fn run(sha: &str, pinned: Option<Option<&str>>) -> Evidence {
    let (_, bundle) = parse_strict(BUNDLE).unwrap();
    let receipt = Receipt {
        ledger_key_id: "k".repeat(64),
        pinned: pinned.is_some(),
        leaf_index: 0,
        tree_size: 1,
        received_at: "t".into(),
        submitter: "s".into(),
        ledger_checked: vec![],
        not_checked: vec![],
        rerun: pinned.flatten().map(|o| (o.to_string(), "why".to_string())),
    };
    Evidence {
        sha256: sha.repeat(64),
        sources: vec![],
        bytes: BUNDLE.to_vec(),
        logs: BTreeMap::new(),
        verdict: Checked::Accepted {
            bundle: Box::new(bundle),
            signer: Signer::Unvouched,
        },
        receipt: Some((vec![], Ok(receipt))),
        attempts: vec![],
    }
}

fn limits(evidence: Vec<Evidence>) -> String {
    let commit = CommitEvidence {
        info: CommitInfo {
            id: "c".into(),
            parents: vec![],
            author: String::new(),
            author_date: String::new(),
            committer: String::new(),
            subject: String::new(),
            trailers: vec![],
        },
        tree: String::new(),
        records_only: false,
        status: Status::Verified,
        accepted: evidence.iter().map(|e| e.sha256.clone()).collect(),
        rejected: vec![],
    };
    let collected = crate::collect::Collected {
        evidence,
        commits: vec![commit],
        records: vec![],
        runs: BTreeMap::new(),
    };
    let trust = Trust::default();
    let input = PackInput {
        repo_url: None,
        base: "b".into(),
        head: "h".into(),
        generated_at: "t".into(),
        collected: &collected,
        trust: &trust,
        ledger_keys: &[],
    };
    let mut o = String::new();
    limits_section(&mut o, &input);
    o
}

#[test]
fn the_report_says_which_runs_a_ledger_re_ran() {
    let text = limits(vec![
        run("a", Some(Some("agrees"))),
        run("b", Some(Some("agrees"))),
        run("c", Some(Some("disagrees"))),
        run("d", Some(Some("could_not_run"))),
        run("e", Some(None)),
        run("f", None),
    ]);
    claim(
        !text.contains("re-runs them yet"),
        &format!("the report says no ledger re-runs:\n{text}"),
    );
    for want in [
        "Of the 6 counted runs",
        "2 (aaaaaaaaaaaa, bbbbbbbbbbbb) a ledger whose key you pinned re-ran itself and agreed",
        "1 (cccccccccccc) a pinned ledger re-ran and got a different result",
        "1 (dddddddddddd) a pinned ledger tried to re-run and could not",
        "1 (eeeeeeeeeeee) a pinned ledger countersigned without re-running",
        "1 (ffffffffffff) no pinned ledger countersigned",
        "for every run no pinned ledger re-ran and agreed on",
    ] {
        claim(
            text.contains(want),
            &format!("missing {want:?} in:\n{text}"),
        );
    }
    let text = limits(vec![run("a", Some(Some("agrees")))]);
    claim(
        text.contains("Who ran the checks beyond the ledger's re-runs")
            && text.contains(
                "1 (aaaaaaaaaaaa) a ledger whose key you pinned re-ran itself and agreed",
            )
            && !text.contains("no pinned ledger countersigned"),
        &format!("one agreed re-run is not reported as the only kind:\n{text}"),
    );
}
