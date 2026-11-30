# vibecheck audit pack manifest, v0

`predicateType`: `https://github.com/heimann/vibecheck-cli/blob/main/compliance/predicates/audit-pack-v0.md`

`manifest.json` is an in-toto Statement v1 whose subjects are every other file in the pack, each by SHA-256 and relative path. `manifest.dsse.json` is the same statement in a DSSE envelope signed by the key in `exporter.pub`.

- `predicate.base`, `predicate.head`: the commit range exported (`base..head`).
- `predicate.generated_at`: from the exporter's clock; self-reported.
- `predicate.exporter_key_id`: SHA-256 of the exporter's public key.
- `predicate.files`: how many subjects.

A checker must reject a pack that has any file the manifest does not list, or lacks one it lists. `verify.py` in every pack does this.
