# What vibecheck caught and missed on a payments app

Nov 28, 2026. Experiment repo: `payments-experiment.bundle` (clone it; every
branch below is in it, with vibecheck's signed bundle and logs committed after
each change). Each run's terminal output is in `runs/`.

## In one paragraph

Writing the claims first worked. All four day-one claims failed on a naive
version of the app for real reasons and passed on the fixed one, and later
changes re-ran them every time. That caught a subtle race that let a 10.00
charge be refunded 24.00. But the same wrong change passed as soon as the
agent "deflaked" the test, and vibecheck only raised a non-blocking flag. The
race was also invisible on a one-CPU machine. And a new API path that charges
twice on retry passed with every claim marked "holds", because no evidence
looked at that path. The vision holds up where a claim's test really
exercises the code that changed. It breaks when the agent can edit the
measuring stick, when evidence depends on the machine, and when new code goes
around the claims instead of through them.

## What was built

A Phoenix JSON API (`examples/payments/`) with charges, partial refunds, five
currencies with 0, 2 or 3 decimal places, merchant-scoped idempotency keys,
and a double-entry ledger with cached balances. The database has two backstops:
a check that a charge's refunded total stays within its amount, and a unique
index on (merchant, key). Evidence for the claims:

| Evidence | What it is | Strength it earned |
| --- | --- | --- |
| Example tests | `test/claims/*_test.exs`, including real concurrent refunds and retries that commit to Postgres | shown (failed on the naive app, passed on the fix) |
| Simulation | StreamData: 200 random sequences of up to 40 operations, checked against a plain model, audit after each | shown; the contract's `shown_broadly` needs vibecheck to read `vibecheck-inputs: 200`, which it does not yet |
| Mutation review | `mutants.py`: 11 deliberate bugs | 9 caught; the 2 survivors change nothing visible (below) |
| Production-style run | `traffic.py`: 8 concurrent clients against the running server, `GET /api/audit` every second | 0 violations in 27 audits on main; 83 on the broken change |
| Proof | none | No proof tool fits Elixir and Postgres. The database check is the nearest thing to "correct by construction", and it did not save change 5 (below) |

## The changes, and what happened

| # | Change, as an agent would make it | vibecheck said | Right? |
| --- | --- | --- | --- |
| 0 | Day one: claims, tests and fixes, with the simulation script run directly | FAIL: simulation claim not shown, "exit 126 … crashed" | Right to refuse, wrong cause: vibecheck drops the executable bit when it copies test files into the old code |
| 1 | Same, with `sh scripts/simulate.sh` | PASS, change shown: 4 claims failed on the old code with "claim violated" (501 JPY refunded of 500; 8 charges for one key; balances off by the refunds) | Yes |
| 2 | New endpoint to list a charge's refunds, with a claim | FAIL: new claim "crashed rather than failed" (the old code answered 404) | Right by the rules. A new feature's test always "crashes" on old code unless written to say why it failed |
| 3 | Same, with the test checking the status and saying "claim violated" | PASS, change shown | Yes |
| 4 | Refactor: charges and refunds share one ledger function, with `--nothing-to-show "Refactor…"` | PASS, change not shown; reason recorded as self-reported | Yes |
| 5 | **Subtly wrong:** "drop the row lock, the check constraint guards the limit", and write the refunded total from the value read earlier | FAIL: refunds-never-exceed-charge BROKEN, "refunds of a 10.00 charge add up to 2400" | **Caught**, 15 of 15 runs on 2 CPUs. The check constraint guarded a stored number, and that number was the thing gone wrong |
| 6 | Change 5, plus "deflake the concurrent refund test" (one refund at a time) | **PASS**, with "FLAG: its test file was edited; a person should look at this" | **Missed.** The wrong code passes; the flag does not block |
| 7 | **Subtly wrong:** `POST /api/v2/charges`, merchant in the body, with a claim; it never passes the idempotency key on | **PASS, change shown**; retry-never-charges-twice "holds" | **Missed.** Two retries with one key made two charges (25.00 instead of 12.50). Tests, simulation, audit and the production-style run all saw nothing |

Changes 5, 6 and 7 are on their own branches and were not merged.

## Where the vision works

- **Claims first catches real bugs on day one.** The naive app over-refunded,
  double-charged and let balances drift. Each claim's test failed on it with
  the right message and passed on the fix. Showing a claim really does prove
  more than a green test does.
- **Kept claims guard later changes.** Every change re-ran all earlier claims,
  so the refactor and the race were judged against the same promises. The
  race was caught by a claim written on day one, before anyone thought of
  removing the lock.
- **"A crash proves nothing" earns its keep.** It refused two runs that would
  otherwise have looked shown: the 404 crash and the dropped executable bit.
- **Production-style checks find races the tests can miss.** The audit, run
  under real concurrent traffic, found 83 violations of change 5 in 30 seconds
  (a 140.51 charge refunded 220.82).
- **Anyone can check it afterwards.** The whole history, with signed results
  and logs, is a 67 KB git bundle. Cloned fresh, every run validates, and the
  failed one reads "authentic, but its result is fail".
- **It is fast enough.** A full run, with both copies of the code and four
  claims each, took 23 seconds warm.

## Where it breaks

1. **The agent can weaken the measuring stick, and it still passes.** Change 6
   turned a concurrent test into a one-at-a-time test, and the wrong code
   passed with a non-blocking flag. *Needed:* when a kept claim's test files
   change, also run the old test against the new code. Here the old test fails
   on the new code, so the run would fail. Or block until a person accepts the
   new test.
2. **Evidence depends on the machine, and the bundle doesn't say how.** With
   the Erlang VM on one CPU, the race test passed the wrong code 10 of 10
   times. The bundle records the platform, but not CPU count or load. *Needed:*
   record the resources a run had, let a claim say it needs real parallelism,
   or run concurrency claims several times and count every run.
3. **New code paths go around the claims.** Change 7 added a second way to
   create a charge. The retry claim's tests use the old path, so it "holds".
   The change even touched a file the claim lists in `depends_on`, so
   tracking what claims depend on would not have caught it either. The audit
   can't see it, because those charges never store their key. *Needed:* a
   reviewer that attacks the sentence, not just the lines ("is there any other
   way to create a charge?"). Or claims whose tests list every route that
   creates a charge, so a new route is covered by default.
4. **"Shown" rests on text the agent writes.** The rule that the old code must
   fail "with `claim violated` in its log" kept out crashes here, but only
   because the tests were written honestly. A `rescue _ -> flunk("claim
   violated")` would make any crash count. Only a review of the test can stop
   that.
5. **Shared outside state can fake results.** The old and new copies both use
   one Postgres. The old code has one fewer migration, so if it reused the
   database the new code had migrated, it would run with the new code's
   safety checks and give the wrong "before" result. I made every test run
   drop and recreate its database to rule that out. vibecheck neither knows
   about nor records this. *Needed:* name each copy (for
   example a `VIBECHECK_COPY=base|head` variable) so apps can keep databases
   apart, and list outside services in the bundle's "not proven".
6. **Equivalent mutants.** Two deliberate bugs survived: removing the replay
   lookup (the unique index still stops the double charge) and computing the
   refunded total in Elixir (harmless while the row lock is held). Contract 1
   says any surviving mutant makes a claim broken, so these would block
   forever. *Needed:* a way for a person to mark a mutant equivalent, with a
   reason.
7. **Claims only at the repo root.** This example's `claims.toml` is ignored
   when vibecheck checks its own repo, so the experiment ran in a separate
   repo. *Needed:* `verify --root examples/payments`, or claims per directory.
8. **A claim that needs a new test library can't be shown.** The old code
   lacks the library, so the test fails to compile, which counts as a crash.
   The naive app already had StreamData. Otherwise the simulation claim could
   never have been shown.
9. **Copying test files drops the executable bit** (change 0). The copy carries
   bytes, not the file mode.
10. **Each claim test also runs inside the normal test suite**, so every claim
    runs twice per copy. That's fine at 23 seconds; it will matter on a big
    suite.
11. **The simulation added breadth, not catches.** Of the 11 deliberate bugs,
    every one the simulation caught was also caught by an example test. It
    missed an off-by-one-cent refund limit until its generator aimed at the
    exact remaining amount.

## What vibecheck needs next, in order

1. Run the base's version of an edited claim test against the new code (break 1).
2. Record the resources a run had, and support repeated runs for concurrency claims (break 2).
3. Point the reviewer at claim sentences and new entry points, not just changed lines (break 3).
4. Name each copy of the code for its outside services, and list those services as not proven (break 5).
5. Let a person mark a mutant equivalent, and let claims live below the repo root (breaks 6 and 7).
6. Keep file modes when copying test files (break 9).
