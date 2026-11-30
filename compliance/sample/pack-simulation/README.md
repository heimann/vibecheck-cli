# vibecheck audit pack

This folder is evidence about a range of code changes, and everything needed to check it without vibecheck.

- `report.md`: the readable report. Start here.
- `controls.json`: each SOC 2, HIPAA, ISO 27001, FDA, EU AI Act, EU CRA, SLSA and insurer requirement, and what this pack shows for it.
- `commits.json`: every commit in the range, the code it holds, and which records cover it.
- `evidence/<sha256>/`: each vibecheck record (`attestation.json`, signed by whoever ran the checks) with its full logs.
- `attestations/` and `attestations.intoto.jsonl`: the same evidence as in-toto statements in DSSE envelopes:
  a vibecheck run statement carrying the signed record, an in-toto test-result, and SLSA provenance for the record.
- `manifest.json` and `manifest.dsse.json`: the SHA-256 of every file, signed by the exporter key in `exporter.pub`.

## Checking it

    python3 verify.py .                    # needs only Python 3.8+
    python3 verify.py . --exporter-key K   # also require that the exporter is K (base64 ed25519)
    python3 verify.py . --producer-key K   # only count records signed by K (repeatable)
    python3 verify.py . --ledger-key L     # only count receipts from ledger key L (repeatable)
    python3 verify.py . --repo /path/to/clone   # also check each commit's code against git

It re-checks every signature and hash, recomputes every pass or fail from the recorded exit codes,
recomputes each commit's status and the control results, and fails on any file it did not expect.
Without `--repo` it cannot confirm that a commit id holds the code listed for it; with `--repo` it can.

The exporter's signature shows who assembled the pack and that nothing changed since. It does not make the
evidence stronger: see "What this evidence does not show" in `report.md`.
