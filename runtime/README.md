# vibecheck-runtime

Evidence from the running app. An app gives a claim in `claims.toml` a
`[claim.runtime]` table (`probes`, `min_observations`, optional `environment`,
default `production`), so changing any of them makes old evidence stale; probes in its code count each check of a claim and
each time it did not hold; the app signs those counts with a key kept for
its environment. This reads the signed files and says, per claim:

    holding         enough checks, as the claim is worded now, from every probe, none failed
    not enough      observed, but too few checks, or a probe never reported
    not observed    nothing accepted about it
    CONTRADICTED    at least one check did not hold, under any wording

`runtime-keys.toml` beside it lists the public key for each environment
(`[[evidence_key]] environment, public_key`) and, under `[not_covered]`, what
each claim's probes do not see:

    version = 0
    app = "keepsake"
    [[evidence_key]]
    environment = "production"
    public_key = "<base64>"
    [not_covered]
    entries-stay-private = ["the export endpoint has no probe"]

Usage:

    vibecheck-runtime check [--keys runtime-keys.toml] [--defs claims.toml] [--pin env=<base64 key>]... [--json] evidence.json...
    vibecheck-runtime records --commit <rev> --out <dir> [--environment production] evidence.json...

`records` reads both files from git at the deployed commit, counts only
observations from that environment made by that exact commit with no
uncommitted changes, and writes one `vibecheck/evidence/v1` record of kind
`runtime` per claim: `holds`, `broken` (any violation, under any wording),
or `inconclusive` (too few checks as worded, or a probe never reported),
into `<dir>/<claim id>/<record sha256>/`, with the app's signed files beside
it as logs. A claim with nothing observed at that commit gets no record. Each
record is signed with this machine's vibecheck key (the one `vibecheck verify`
uses; run `vibecheck init` first), so `vibecheck evidence add <dir>` can check
and commit it beside the code. The body adds
`environment`, `min_observations`, `observed_as_worded`, `probes` and
`sources` to the contract's runtime body (contract 3).

`vibecheck_runtime::sources::check_record` re-derives a record from its
logs: each source must be signed by the key listed for its environment, and
the counts, `min_observations` and outcome must follow from them.

Exit 0 when nothing is contradicted and every file is accepted, 1 otherwise,
2 for usage or a bad claims file.

Adding `[claim.runtime]` to an existing claim changes its definition: verify
flags "its runtime settings changed" for a person, and the claim's earlier
test evidence no longer counts, so its test must be shown again.

A repo with no `runtime-keys.toml` is still read from the earlier
`runtime-claims.toml` (the same keys, plus `[[claim]] id, probes, min_checks,
not_covered` entries); a claim set up in both is an error.

`--pin environment=<base64 public key>` (repeatable, also on `records`)
replaces every key in `runtime-keys.toml`, for a reader such as the ledger
that registered its own keys and must not trust one edited into the repo.
`--json` gives each claim's `standing` (`not_observed`, `not_enough`,
`holding`, `contradicted`) and, per environment, `violation_ids`: the app's
ids of observations that recorded a violation. Rows are never rewritten, so
a new id is a new violation.

## What keeps it from a false pass

- A file is accepted only if signed by the key the claims file lists for the
  environment the file names. The local key cannot sign production records.
- The signature covers the exact payload bytes; editing any count refuses the file.
- A violation contradicts the claim even when the claim has since been reworded.
  Checks made under other wording never count towards holding.
- Every probe a claim lists must report; a silent probe is not enough.
- When the claim's environment reported at all, it decides. Evidence from
  anywhere else is shown as "holding, but not where it counts", never as holding.
- A row seen in two overlapping exports counts once; the same row with
  different counts is a problem, not a pass.

## What it does not show

That the probes check what the sentence says, that the app recorded every
request (held-back counts are lost if a node crashes), or that nobody deleted
rows before export. Each claim also lists what its probes do not see.

## File format (`vibecheck/runtime-evidence/v0`)

    {"payload": "<JSON text>", "alg": "ed25519", "key_id": "<sha256 of public key>",
     "public_key": "<base64>", "sig": "<base64 signature over payload's bytes>"}

The payload carries `schema`, `app`, `environment`, `exported_at_ms`,
`from_ms`, `to_ms`, `exporter` (release, source_dirty, boot), `claims` (id to
wording in the exporting code), and `observations` (id, claim, probe,
environment, release, source_dirty, boot, from_ms, to_ms, checked, violated).
