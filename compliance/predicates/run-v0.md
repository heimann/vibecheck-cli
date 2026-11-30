# vibecheck run predicate, v0

`predicateType`: `https://github.com/heimann/vibecheck-cli/blob/main/compliance/predicates/run-v0.md`

An in-toto Statement v1 carrying one vibecheck run, unchanged.

- `subject`: two descriptors, `{"gitTree": <tree attested>}` (the commit's tree without `.vibecheck/`) and `{"gitCommit": <head commit>}`.
- `predicate.attestation`: the producer-signed `vibecheck/attestation/v0` bundle, byte for byte as JSON. Its own `signature` can be re-checked from this statement alone: ed25519 over the canonical JSON of the bundle without `signature`, with the key in `signature.public_key`.
- `predicate.logs`: `[{path, sha256, bytes}]`, the logs the bundle names. The files are in the pack under `evidence/<bundle sha256>/`.
- `predicate.found_at`: where the exporter found the bundle (`<commit>:.vibecheck/out/<dir>` or a `refs/vibecheck/results/...` ref).
- `predicate.exporter_checked`: what the exporter checked before including it.
- `predicate.not_proven`: what the run does not show. Never empty.

The DSSE envelope around it is signed by the exporter, not the producer. That signature shows who assembled the pack; it adds nothing to the evidence.
