# Proofs as evidence: what they buy and what they cost

This covers the sample health service in `examples/health/` and the
`vibecheck-proof` tool in `proofs/`, which turns a Verus run into a signed
evidence record with the strength label `proved` (contract 1's
`vibecheck/evidence/v1`).

## The sample

- `examples/health/core` (crate `health-core`) holds patients, consents
  and the audit log, all in private fields. Verus proves every public
  function, in strict mode (`--no-cheating`: no `assume`, `admit` or
  `external_body` anywhere in the crate). That comes to 29 items and 0 errors
  in about 25 seconds cold, and under 2 seconds warm.
- `examples/health/service` (crate `health-service`) is the HTTP layer. It
  works out who is asking from request headers, calls the store, and writes
  one log line per request. It is not proved. Its two claims are backed by
  ordinary tests.
- `examples/health/claims.toml` lists five claims:

| Claim | Backed by | Strength |
|---|---|---|
| `read-needs-consent`: records only go out while that patient's consent for that clinician is on file; revoking stops the next read; a grant gives no one else access | Verus | proved |
| `export-deidentified`: the research export holds only research-consenting patients, each row exactly an age band, 3-digit ZIP and diagnosis | Verus | proved |
| `audit-every-read`: every record or export handed out is audited first; the log only grows | Verus | proved |
| `logs-no-patient-data`: request logs never hold names, record numbers, birth years, ZIPs, notes or the URL's patient id | one test | checked |
| `refused-looks-missing`: a refused read looks exactly like a missing patient | one test | checked |

Run it from the repo root (needs Verus on `PATH`, see `AGENTS.md`):

    cargo build --release -p vibecheck-proof
    ./target/release/vibecheck-proof run    --claims examples/health/claims.toml
    ./target/release/vibecheck-proof status --claims examples/health/claims.toml
    ./target/release/vibecheck-proof show   .vibecheck/evidence/<claim>/<record>
    ./target/release/vibecheck-proof statement read-needs-consent --claims examples/health/claims.toml

## How a proof becomes evidence

1. `run` checks out the committed code into a fresh worktree, deletes
   `.vibecheck/` from it, and runs the claim's command,
   `./scripts/verus-verify.sh <crate>`, with a scrubbed environment and a
   timeout. The script always passes `--no-cheating` and prints Verus's own
   JSON results into the log.
2. It reads out the **statement**: the signatures and `requires`/`ensures`
   of the functions the claim names, plus every spec function, struct, enum
   and const they mention, followed until nothing new turns up. Comments,
   indentation and function bodies are left out. The claim pins the
   statement's hash (`[claim.proof] statement_sha256`). A person sets that
   pin after reading `vibecheck-proof statement <id>` and agreeing that it
   means the sentence.
3. It writes a record whose body holds the checker step, the Verus version
   and summary, each named function's result, the full statement, the
   pinned hash, everything **assumed**, the code in the crate that Verus
   does not check, and the input files. It signs the record with the
   machine's vibecheck key and commits it under
   `.vibecheck/evidence/<claim>/<record sha256>/`.
4. Readers trust none of it as written. `status` and `show` re-check the
   signature, re-hash the log, and re-read Verus's results from the log.
   They then recompute the outcome and require it to match. They also
   re-extract the statement from the code at the commit being asked about.

A proof record counts as `holds` / `proved` only if all of these are true:
the checker exited 0, Verus ran in strict mode with 0 errors, every named
function is in Verus's own list as proved, and the statement the code proves
now is exactly the pinned one. A failed or unpinned proof is `inconclusive`,
never `holds`. Evidence goes **stale** when any file under the claim's
`depends_on` changes. For a proof claim, `depends_on` must include the whole
crate, so editing the proved code always forces a re-run.

What every proof record lists as assumed, besides contract 1's minimum:
that Verus, Z3 and rustc are correct; that vstd's models of `Vec` and
integers match std; that memory and hardware work (running out of memory is
not modelled); that Rust's privacy rules keep other crates out of the
store's fields; every `requires` clause callers must meet; the claim's own
`assumes` lines; and any code in the crate outside `verus!`.

## What happened on realistic changes

These ran on a local branch, `demo`, and were not pushed. Each was run with
`vibecheck-proof run` and then `status`.

1. **Harmless refactor** (preallocating a `Vec` in `revoke_consent`). Before
   re-running, all five claims went `stale`, naming
   `examples/health/core/src/lib.rs`. After re-running, all five held again.
   The statement was unchanged, so nobody had to re-read anything.
2. **The export starts sending full ZIP codes** (`zip3: p.zip`). Verus
   refused it: `postcondition not satisfied … row == deidentify(*p, year)`,
   pointing at the line. All three proof claims went `unproven`, because
   one crate is one proof run. The test claims still held. Exit 1.
3. **Someone "fixes" the proof** by changing the rule itself
   (`deidentify` now copies the full ZIP). Verus accepts this, so a plain
   "did the proof checker pass" gate would have passed a privacy leak.
   Here, `export-deidentified` and `audit-every-read` (whose statement
   also mentions the export) went `unproven`: "the code now proves a
   different statement than the claim pins; a person must read it and
   re-pin". `read-needs-consent` still held, correctly, because its
   statement does not mention the export. 3 of 5 held, exit 1.
4. **The web layer logs the request path** "for debugging". No proof
   covers the web layer, so all three proofs still held. The test caught
   it: `logs-no-patient-data` went `broken` ("log line leaks
   /patients/7"). This is why the weaker evidence matters.
5. **A stored proof log is edited by hand.** `show` says "Can't tell: …
   log was changed. It does not count." `status` lists it as ignored and
   uses the earlier untouched record for the same code instead.

6. **A leak the proof passed** (found by the simulation thread). The
   store accepted any number as a ZIP code, and the de-identification rule
   took "the first three ZIP digits" as `zip / 100`. A patient admitted
   with ZIP 1234567 was exported with ZIP prefix 12345: five digits, which
   the sentence of `export-deidentified` says never happens. Verus passed
   anyway (29 verified, 0 errors), because the proved statement only said
   the output equals `zip / 100`, and the code did exactly that.

   The fix is at two levels. The store now refuses ZIP codes above 99999
   (proved: `p.zip > MAX_ZIP ==> !added`), and the web layer answers 400.
   The pinned statement now also says what the sentence says about the
   actual output: every exported row has `zip3 <= MAX_ZIP / 100`, that is,
   at most three digits. A record with a longer ZIP is left out of the
   export rather than exported. Each row below is one Verus run in strict
   mode, plus a test that admits ZIP 1234567 and exports:

   | Code | Verus | Seven-digit ZIP |
   |---|---|---|
   | Old code, old statement | passes, 29 verified | admitted, exported as 12345 |
   | New code, new statement | passes, 30 verified | refused at admission |
   | New statement, both guards removed | **fails**, 2 errors | not run: Verus refuses the code |
   | New statement, admission check removed | **fails** on `p.zip > MAX_ZIP ==> !added` | not run: Verus refuses the code |
   | New statement, export filter removed | **fails** on the three-digit rule for the export's rows | not run: Verus refuses the code |

   Changing the statement changed the pins of `export-deidentified` and
   `audit-every-read` (its statement includes the export), so both read
   "proves a different statement than the claim pins" until re-pinned. The
   agent re-pinned them; a person should still read
   `vibecheck-proof statement export-deidentified`. A regression test in
   `examples/health/service/tests/http.rs` fails on the old code ("a
   seven-digit ZIP was admitted").

## What proofs buy

- **All inputs, not some.** The tests check a handful of patients. The
  proof covers every store state and every request sequence the API
  allows, including the ones nobody thought to test: revoking a consent
  that was granted twice, an export with zero consenting patients, a
  full audit log.
- **The claim is written down exactly.** The pinned statement is what was
  proved, readable by an auditor, with nothing to argue about at the
  level of "do these tests mean that".
- **Cheap to re-run.** On this crate it is cheaper than the test suite
  (about 2 seconds warm), so it can run on every change.
- **It notices the sneaky change.** Combined with the pinned statement,
  weakening the rule to make the proof pass (change 3) is caught and sent
  to a person, not passed.

## What proofs cost, and what they do not cover

- **Writing them.** The proved core is about 500 lines, of which about 60
  are specs, loop invariants and proof hints that exist only for Verus. The
  first full attempt failed 2 of 29 items, and each fix needed knowing how
  Verus thinks (triggers, `=~=`, `Vec` equality). Changing the core now
  means keeping those invariants right. This is real, specialised work.
- **The code has to fit Verus.** No `String`, no `HashMap`, no closures
  over the data, and no async. Names are stored as `Vec<u8>`. The web layer,
  JSON and logging are outside, unproved.
- **A proof is only as good as its statement.** The most important review is
  of the spec, not the code. Some things a proof cannot settle at all:
  whether an age band, 3-digit ZIP and diagnosis identify someone is a
  de-identification judgement. A rare diagnosis in a small ZIP area can.
  That is listed in the record's assumptions.
- **The edges stay trusted.** Who the caller is comes from headers
  (stand-in authentication, assumed). The audit log lives in memory and is
  lost on restart (assumed). A refused read is logged by the code, but the
  proof also allows it to go unlogged when the log is full, so the claim
  was narrowed to what is proved: only data handed out is guaranteed an
  entry. The honest sentence came out weaker than the first draft. Finding
  that is part of what the proof is for.
- **A proof proves the statement you pinned, not the sentence you meant.**
  See the section below.
- **The statement reader is a scanner, not a Rust parser.** It is tested,
  and any change to the statement changes the hash. So a confusion in it
  can raise a false alarm but not silently pass, except for one known gap:
  a character literal holding `"` could make it read the wrong text.
- **"Proved" is still self-declared.** The agent holds the signing key and
  chose the command. A ledger re-run (contract 1's `re_ran`) is what would
  make this trustworthy to someone who does not trust the agent.

## A proof is only as good as its pinned statement

The ZIP leak is the clearest lesson in this sample. Nothing was wrong with
the proof: Verus correctly proved that the code met the statement. The
statement was wrong. It described *how* the prefix is computed (divide by
100) instead of *what* the sentence promises about the output (at most
three digits), and the two agree only for inputs nobody had bounded.

What this means for proved claims:

- **"Proved" is a fact about the statement, not the sentence.** The label
  says a checker accepted a proof of the pinned text. Whether that text
  means the sentence is the one step no checker does, which is why every
  proof record lists "that the sentence and the evidence mean the same
  thing" as not proven, and why a person pins the statement.
- **State properties of the output, not restatements of the code.** A
  spec that mirrors the implementation (`zip3 == zip / 100`) proves the
  code does what it does. A spec that states the promise (`zip3 <= 999`)
  can catch the code doing something else. Good pins have both: the exact
  rule, and the property the sentence actually promises.
- **Bound the inputs at the proved boundary.** A guarantee about outputs
  usually needs a guarantee about what got in. Here that is the
  admission check, proved in the same statement.
- **Weaker evidence finds what the statement forgot.** The simulation
  checked the store against a plain model written from the sentences, not
  from the specs, so it could disagree with both. Proofs and simulation
  are complements: the proof covers every input of the statement; the
  simulation tests the statement against the sentence.
- **The pin made the fix visible.** Strengthening the rule changed the
  pinned statements, so two claims stopped holding until someone re-read
  them. The same mechanism that catches someone quietly weakening a rule
  also forces a review when it is strengthened.
- **A proof needs a second witness (contract 8).** A claim that requires
  `proved` now holds only when an independent test, simulation or
  comparison also holds at the same files; with the proof alone it is
  `weak`, and a failing witness makes it `broken`. Each health proof claim
  has one in `examples/health/core/tests/<claim id>.rs`, which
  `vibecheck-proof run` runs and records as test evidence for that claim.
  They are written from the sentences, never the Verus definitions: the
  export witness reads the ZIP prefix off the written-out digits rather
  than dividing by 100, and fails on the store from before the ZIP fix.
  On copies of the store with bugs put in on purpose (reads ignoring
  consent, revoke doing nothing, a read without its audit entry, the full
  ZIP exported, non-consenting patients exported), every one failed.
  That a witness really was written independently is the author's
  say-so, and every view of the claim says so.


## Gaps against contract 1 (sent to the core thread)

- The `proof` body above is a draft proposal. Contract 1 has only `after`.
- `[claim.proof]` in `claims.toml` is new. Claims without it hash exactly
  as contract 1 says.
- Test records here carry `inputs` in their body, which contract 1 does
  not list. A strict reader would reject them.
- A failed proof is `inconclusive`, not `broken`: a proof that does not go
  through does not show the sentence is false.
- `claims.toml` lives in `examples/health/`, not at the repo root, so it
  does not change vibecheck's own run. The contract only defines the root
  file.
- `deps_sha256` glob matching and record storage are done locally until the
  core ships `vibecheck deps` and `vibecheck evidence add`.
