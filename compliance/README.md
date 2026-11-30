# compliance: audit packs from vibecheck records

`vibecheck-audit export` turns the vibecheck records in a repository into an
audit pack for a range of commits, which an auditor, regulator, insurer or
counterparty can check offline with no vibecheck install. It is a separate
program from `vibecheck`, so install it on its own:

    cargo install --locked --git https://github.com/heimann/vibecheck-cli vibecheck-audit
    vibecheck-audit export --base <ref> --out <dir> [--head <ref>] \
        [--trusted-key <file>]... [--ledger-key <file>]... [--key <file>] [--at <RFC 3339>]
    python3 <dir>/verify.py <dir> [--producer-key <b64>]... [--ledger-key <b64>]... [--repo <clone>]

The exporter reads committed bundles under `.vibecheck/out/` at the head and
any fetched `refs/vibecheck/results/*`. It checks each bundle the way
`vibecheck validate` does, matches bundles to commits by the exact code they
attest, and never counts one that fails a check. `--trusted-key` pins the
keys allowed to have produced evidence. `--key` (default
`~/.config/vibecheck/signing_key`) signs the pack. `--ledger-key` pins ledger
keys (with none, the team server key `vibecheck login` saved in
`~/.config/vibecheck/ledger_keys`): a run counts as countersigned only with a valid `receipt.json` beside the bundle
from one of them. `vibecheck submit` saves that receipt in the working copy
and does not commit it, so the export also reads it there, but only for a
bundle the repository holds: nothing in the working copy adds a run.
A ledger retries a re-run that could not run, and each new receipt replaces
`receipt.json`; the export also reads the earlier versions from git history.
The receipt that decides a run is, in order: a pinned re-run that disagreed
(the run counts as failed), one that agreed, one that could not run, a plain
countersignature. Every other receipt goes in the pack under the run's
`attempts/`, and the report names how many re-runs could not run first. A receipt shows what the ledger received
and when; it never counts as someone else running the checks.

Per-claim evidence records under `.vibecheck/evidence/` at the head (the test
records verify writes, and review, simulation, runtime, comparison and proof
records added with `vibecheck evidence add`) are checked with the core's own
checker and counted by the gate's own claim graph at each run's exact code
(self-signed trust, evidence reused only on the same code). A run shows its
change only when no claim there is broken and every kept claim that held for
its old cases only is cleared by other evidence there, such as a review; a
record that does not check out leaves a run not shown, since it might be one
that says broken, unless it says (read without checking, and the pack copies
it under `unchecked/` so a reader can see) it was made for another wording or
other dependencies of a claim at that run's code. Records `vibecheck evidence
retire` moved to `.vibecheck/retired/` are read by the gate's rule: a retired
record never counts as holding, one that checks out and says broken still
counts as broken, and the report lists each retirement with its reason (the
reason itself is not checked). The pack copies the records under `records/` and
lists them, each run's claim states and the claim definitions in
`claims.json`. `verify.py` re-checks test, review, comparison, runtime and
simulation records offline (signature, logs, outcome from the body, and any
ledger receipt beside them). For a simulation record it rebuilds the numbers
from the driver log, and with `--repo` confirms the run replayed and passed
every case kept in the claim's `*.sim-regressions.jsonl` files at that commit.
For a proof record it re-reads Verus's own output in the log and counts it as
proved only for a strict run of the statement the claim pins. With
`--repo` it also checks that no record committed at the head was left out.

## What a pack holds

- `report.md`: the readable report, with every limit spelled out.
- `controls.json`: 31 requirements across SOC 2, HIPAA, ISO 27001, FDA, the
  EU AI Act, the EU CRA, SLSA and insurer questionnaires, each "shown",
  "partly shown" or "not shown" for this pack, with what it does not show.
- `commits.json`, `summary.json`: every commit, its code, and the records
  that cover it.
- `evidence/<sha256>/`: the signed records and full logs, unchanged.
- `attestations/`: per record, in-toto statements in DSSE envelopes: a
  vibecheck run statement ([run-v0](predicates/run-v0.md)), an in-toto
  test-result v0.1, and SLSA Provenance v1 ([build type](predicates/verify-build-type-v0.md)).
- `manifest.json` / `manifest.dsse.json`: every file's hash, signed
  ([audit-pack-v0](predicates/audit-pack-v0.md)).
- `verify.py`: the offline checker (Python standard library only).

## Rules the pack follows

- A control is never more than its ceiling in `controls.toml`, and is "not
  shown" if any fact it needs fails. Human approval is false until
  vibecheck records it. Re-running holds only when every counted run has a
  receipt from a pinned ledger saying it re-ran the run and agreed (the
  ledger re-runs runs, not evidence records, and only for repos it mirrors); behavior claims hold only when every
  passing run in the range shows its change.
- A commit is "verified" only if accepted runs on its exact code passed and
  none failed. Disagreeing runs are "inconsistent", never verified.
- `verify.py` trusts nothing the pack says about itself. It recomputes every
  result and rejects a pack that claims more than it can confirm, even one
  re-signed with the exporter's own key.

## Files here

- `controls.toml`: the control map. `docs/requirements.md`: research and sources.
- `docs/underwriting-memo.md`: what an insurer would need.
- `sample/make-sample.sh`: builds a small dose-calculator app with real
  vibecheck runs and claims, and exports `sample/pack/` (a messy branch) and
  `sample/pack-first-change/` (one clean change, the best case today), and
  `sample/pack-old-cases-only/` (a fix that passes but touches code an earlier
  claim depends on, so that claim holds for its old cases only, and whose
  review finds a break the new claim's test misses, so the change counts as
  not shown), and, when `vibecheck-sim` sits beside the vibecheck binary,
  `sample/pack-simulation/` (a change whose claim is shown broadly by a
  simulation over 1000 generated inputs that also replays one kept case),
  and `sample/pack-shown-again/` (a change that extends the cap claim's test
  so it fails on the old code, which shows that kept claim again; the other
  kept claims it touched still hold for their old cases only), and
  `sample/pack-test-only/` (a run that skips a check because none of its
  files changed, which counts for nothing, and a change that edits only the
  cap claim's test, which then runs on the code from before the cap and
  fails there, so the cap claim is shown again), and `sample/pack-retired/`
  (the reviewed rounding fix after its broken review and its test record were
  retired: the claim still counts as broken, and a copy of the review made
  for an earlier wording of the claim, which no longer checks out, does not
  keep the run from counting).
  The first change and the rounding fix are reviewed with `vibecheck review`,
  and with a ledger each review record is sent for its own receipt; a record
  the ledger refuses stays self-signed, and the sample says so. With
  `VIBECHECK_SAMPLE_LEDGER` and `VIBECHECK_SAMPLE_LEDGER_TOKEN` it also sends
  each run to a ledger, as the committed samples were.
  A review counts as reviewed only from two verified, differing sessions
  (the author's, from its run bundle, and the reviewer's), both issued by a
  ledger key the reader pins; session names a reviewer wrote itself read
  "can't tell". The sample keeps the first-change review both ways: as
  `vibecheck review` wrote it, and signed again by two sessions that
  `sample/sessions.py` issues offline with a sample ledger key. That key is
  the sample's own stand-in for a ledger, so it shows the check works, not
  that anyone signed in. `verify.py` counts the second one only with
  `--ledger-key` naming that key, and refuses a pack that calls a review
  reviewed when it cannot check both sessions.
- `tests/export.rs`: runs the sample end to end and tampers with it. Needs
  `python3` and `git`. `tests/old_cases_only.rs` checks the third pack, and
  `tests/claim_records_sessions_plainly.rs` checks how review records are read and counted, and
  `tests/simulation_records.rs` checks the offline re-check of simulation records, and
  `tests/skipped_and_origin.rs` checks skipped checks and origin reruns.
