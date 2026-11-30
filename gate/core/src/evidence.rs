//! Evidence records: the core's checker (`vibecheck_core::evidence`), so the
//! gate, verify and the audit pack apply one set of rules. Its tests stay
//! here, where the gate's test kit builds records.

pub use vibecheck_core::evidence::*;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claims::{parse, Defined};
    use crate::strength::Strength;
    use crate::testkit::{self as kit, At};
    use serde_json::json;
    use vibecheck_core::keys::decode_public_key;
    use vibecheck_core::keys::TrustedKey;

    fn setup() -> (Defined, At) {
        let claims = parse(
            b"version = 0\n[[claim]]\nid = \"a\"\nsays = \"x\"\n[claim.test]\nrun = \"t\"\nfiles = [\"t.js\"]\nfails_with = \"AssertionError\"\n",
        )
        .unwrap();
        let at = At {
            commit: "1".repeat(40),
            tree: "2".repeat(40),
            deps: "3".repeat(64),
        };
        (claims[0].clone(), at)
    }

    fn pinned() -> Vec<TrustedKey> {
        vec![decode_public_key(&kit::public_b64(&kit::key(2))).unwrap()]
    }

    fn signed(mut d: kit::Draft) -> kit::Draft {
        kit::sign_producer(&mut d, &kit::key(9));
        d
    }

    /// A session statement from the pinned ledger, key(2), for key(5).
    fn statement(id: &str) -> vibecheck_core::session::Statement {
        let (ledger, session) = (kit::key(2), kit::key(5));
        let mut v = json!({"schema": "vibecheck/session/v0", "session_id": id,
            "public_key": kit::public_b64(&session), "key_id": kit::key_hex(&session),
            "team": "acme", "account": "octo", "kind": "agent",
            "issued_at": "2026-11-28T00:00:00.000Z", "expires_at": "2026-11-29T00:00:00.000Z",
            "ledger_id": kit::key_hex(&ledger),
            "signature": {"alg": "ed25519", "key_id": kit::key_hex(&ledger),
                          "public_key": kit::public_b64(&ledger), "sig": ""}});
        let sig = vibecheck_core::keys::sign(
            &ledger,
            &vibecheck_core::bundle::signing_bytes(&v).unwrap(),
        );
        v["signature"]["sig"] = json!(sig);
        serde_json::from_value(v).unwrap()
    }

    fn with_session(mut d: kit::Draft, id: &str, lines: &[&str]) -> kit::Draft {
        for l in lines {
            d.value["not_proven"].as_array_mut().unwrap().push(json!(l));
        }
        let me = (statement(id), kit::key(5));
        vibecheck_core::session::attach(&mut d.value, Some(&me)).unwrap();
        signed(d)
    }

    #[test]
    fn a_session_block_must_check_out_and_is_known_only_under_a_pinned_ledger() {
        use vibecheck_core::session::{NOT_PROVEN_PEOPLE as PEOPLE, NOT_PROVEN_WINDOW as WINDOW};
        let (c, at) = setup();
        let d = with_session(kit::test_draft(&c, &at, true), "s_1", &[PEOPLE, WINDOW]);
        let v = check(&kit::raw(&d), &pinned()).unwrap();
        assert_eq!(v.session.map(|s| s.session_id).as_deref(), Some("s_1"));
        assert_eq!(check(&kit::raw(&d), &[]).unwrap().session, None);
        // Both not_proven lines are required.
        let d = with_session(kit::test_draft(&c, &at, true), "s_1", &[PEOPLE]);
        assert!(check(&kit::raw(&d), &pinned())
            .unwrap_err()
            .contains("not_proven"));
        // An edited block fails even when the producer signs again.
        let mut d = with_session(kit::test_draft(&c, &at, true), "s_1", &[PEOPLE, WINDOW]);
        d.value["session"]["statement"]["account"] = json!("mallory");
        assert!(check(&kit::raw(&signed(d)), &pinned()).is_err());
        // A review must name its own session as the reviewer's.
        let mut r = kit::review_draft(&c, &at, 2, 0);
        r.value["body"]["reviewer_session"] = json!("s_other");
        let r = with_session(r, "s_1", &[PEOPLE, WINDOW]);
        let e = check(&kit::raw(&r), &pinned()).unwrap_err();
        assert!(e.contains("reviewer_session"), "{e}");
    }

    #[test]
    fn strength_follows_from_the_body_not_the_label() {
        let (c, at) = setup();
        let v = check(&kit::raw(&signed(kit::shown_draft(&c, &at))), &[]).unwrap();
        assert_eq!(
            (v.outcome, v.strength),
            (Outcome::Holds, Some(Strength::Shown))
        );
        assert_eq!(v.trust, Trust::SelfSigned);
        // The matched line must really be a line of the old-code log.
        let mut d = kit::shown_draft(&c, &at);
        d.value["body"]["matched_line"] = json!("AssertionError: something else");
        let e = check(&kit::raw(&signed(d)), &[]).unwrap_err();
        assert!(e.contains("body gives"), "{e}");
        // A failing test labelled holds.
        let mut d = kit::test_draft(&c, &at, false);
        d.value["outcome"] = json!("holds");
        d.value["strength"] = json!("checked");
        assert!(check(&kit::raw(&signed(d)), &[]).is_err());
        // A holding test that claims more than it showed.
        let mut d = kit::test_draft(&c, &at, true);
        d.value["strength"] = json!("shown");
        assert!(check(&kit::raw(&signed(d)), &[]).is_err());
    }

    #[test]
    fn edits_after_signing_are_refused() {
        let (c, at) = setup();
        let d = signed(kit::test_draft(&c, &at, true));
        let mut raw = kit::raw(&d);
        raw.logs
            .insert("logs/after.log".into(), b"edited\n".to_vec());
        assert!(check(&raw, &[]).unwrap_err().contains("does not hash"));
        let mut d2 = signed(kit::test_draft(&c, &at, true));
        d2.value["claim"]["says"] = json!("y");
        assert!(check(&kit::raw(&d2), &[])
            .unwrap_err()
            .contains("producer signature"));
        let mut extra = kit::test_draft(&c, &at, true);
        extra.value["note"] = json!("hi");
        assert!(
            check(&kit::raw(&signed(extra)), &[]).is_err(),
            "unknown field"
        );
    }

    #[test]
    fn only_a_pinned_ledgers_receipt_for_these_bytes_raises_trust() {
        let (c, at) = setup();
        let mut d = signed(kit::test_draft(&c, &at, true));
        kit::countersign(&mut d, &kit::key(2), kit::RERUN);
        assert_eq!(check(&kit::raw(&d), &pinned()).unwrap().trust, Trust::ReRun);
        assert_eq!(check(&kit::raw(&d), &[]).unwrap().trust, Trust::SelfSigned);
        let mut c2 = signed(kit::test_draft(&c, &at, true));
        kit::countersign(&mut c2, &kit::key(2), kit::COUNTERSIGNED);
        assert_eq!(
            check(&kit::raw(&c2), &pinned()).unwrap().trust,
            Trust::Countersigned
        );
        // A receipt moved onto another record proves nothing about it.
        let mut other = signed(kit::test_draft(
            &c,
            &At {
                deps: "4".repeat(64),
                ..at.clone()
            },
            true,
        ));
        other.receipt = d.receipt.clone();
        let v = check(&kit::raw(&other), &pinned()).unwrap();
        assert_eq!(v.trust, Trust::SelfSigned);
        assert!(v.receipt_problem.is_some());
        // A receipt from a ledger nobody pinned is self-signed too.
        let mut rogue = signed(kit::test_draft(&c, &at, true));
        kit::countersign(&mut rogue, &kit::key(7), kit::RERUN);
        assert_eq!(
            check(&kit::raw(&rogue), &pinned()).unwrap().trust,
            Trust::SelfSigned
        );
    }

    #[test]
    fn review_and_runtime_rules() {
        let (c, at) = setup();
        let get =
            |d: kit::Draft| check(&kit::raw(&signed(d)), &[]).map(|v| (v.outcome, v.strength));
        let reviewed = (Outcome::Holds, Some(Strength::Reviewed));
        // Session names the reviewer wrote itself prove nothing.
        assert_eq!(
            get(kit::review_draft(&c, &at, 3, 0)).unwrap(),
            (Outcome::Inconclusive, None)
        );
        // Two verified sessions that differ, under a pinned ledger.
        let verified = signed(kit::verified_review(&c, &at, 3, 0, &kit::key(2)));
        let v = check(&kit::raw(&verified), &pinned()).unwrap();
        assert_eq!((v.outcome, v.strength), reviewed);
        // The same record, with no ledger pinned, cannot say who made it.
        let v = check(&kit::raw(&verified), &[]).unwrap();
        assert_eq!((v.outcome, v.strength), (Outcome::Inconclusive, None));
        // An author bundle for other code is refused, whatever it signs.
        let other = At {
            commit: at.commit.clone(),
            tree: "3".repeat(40),
            deps: at.deps.clone(),
        };
        let elsewhere =
            kit::with_verified_sessions(kit::review_draft(&c, &at, 3, 0), &other, &kit::key(2));
        assert!(check(&kit::raw(&signed(elsewhere)), &pinned()).is_err());
        assert_eq!(
            get(kit::review_draft(&c, &at, 3, 1)).unwrap(),
            (Outcome::Broken, None)
        );
        assert_eq!(
            get(kit::review_draft(&c, &at, 0, 0)).unwrap(),
            (Outcome::Inconclusive, None)
        );
        // A reviewer that says it is someone else without saying who is not believed.
        let mut same = kit::review_draft(&c, &at, 3, 0);
        same.value["body"]["reviewer_session"] = json!(null);
        assert!(get(same).is_err());
        let observed = (Outcome::Holds, Some(Strength::Observed));
        assert_eq!(get(kit::runtime_draft(&c, &at, 5, 0)).unwrap(), observed);
        // Broken runtime records keep the runtime part's `observed` label.
        let broken = get(kit::runtime_draft(&c, &at, 5, 2)).unwrap();
        assert_eq!(broken.0, Outcome::Broken);
        let mut wrong = kit::runtime_draft(&c, &at, 5, 0);
        wrong.value["body"]["deployed_commit"] = json!("9".repeat(40));
        assert!(get(wrong).is_err());
        let mut thin = kit::runtime_draft(&c, &at, 5, 0);
        thin.value["body"]["min_observations"] = json!(6);
        assert!(get(thin).is_err(), "holds with too few observations");
    }

    /// "Reviewed" follows the verified sessions, never the names a reviewer
    /// writes: names that differ do not hide one session reviewing itself,
    /// and sessions that differ count only under the ledger that issued them.
    #[test]
    fn reviewed_follows_verified_sessions_not_names() {
        let (c, at) = setup();
        let ledger = kit::key(2);
        let reviewed = (Outcome::Holds, Some(Strength::Reviewed));
        let read = |d: &kit::Draft, keys: &[TrustedKey]| {
            let v = check(&kit::raw(d), keys).unwrap();
            (v.outcome, v.strength)
        };
        // A tampered reviewer: its body names two different sessions, but it
        // signs with the session that also signed the author's bundle.
        let mut tampered = kit::verified_review(&c, &at, 3, 0, &ledger);
        tampered.value["body"]["author_session"] = json!("someone-else");
        tampered.value["body"]["reviewer_session"] = json!("author-session");
        let author = kit::key(201);
        let st = kit::session_statement(&ledger, &author, "author-session");
        vibecheck_core::session::attach(&mut tampered.value, Some(&(st, author))).unwrap();
        let tampered = signed(tampered);
        assert_eq!(tampered.value["body"]["same_session"], json!(false));
        assert_eq!(read(&tampered, &pinned()), (Outcome::Inconclusive, None));
        // Two different verified sessions, but the reader pinned a ledger
        // other than the one that issued them.
        let honest = signed(kit::verified_review(&c, &at, 3, 0, &ledger));
        assert_eq!(read(&honest, &pinned()), reviewed);
        let elsewhere = vec![decode_public_key(&kit::public_b64(&kit::key(3))).unwrap()];
        assert_eq!(read(&honest, &elsewhere), (Outcome::Inconclusive, None));
    }
}
