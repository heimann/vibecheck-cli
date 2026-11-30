# What regenerating code from its claims showed

**Short answer:** with the claims vibecheck has today, the evidence cannot
decide whether regenerated code is acceptable. For both modules with real
rules in them, every regeneration passed every claim and still behaved
differently from the original (8 of 8). After one round of adding a claim
for each difference we found, the next set of regenerations matched the
original everywhere we looked (11 of 11 accepted ones). Getting there more
than doubled the claims and roughly tripled their tests. The sentences alone
were not enough either: the tests carry part of the spec.

**A module of a real app (payments refunds) told a different story.** With
the claims and their tests, all 4 rewrites matched the original exactly: the
rest of the app (its money parser, its ledger, its database constraints)
already pins down most of what the refunds module does. From the claim
sentences alone, all 3 passed every claim, including tests they never saw,
and all 3 behaved differently in the same way: they refused a refund whose
request named another currency. Two new claims closed that: all 4 of the
next tries that passed matched the original, and a fifth was rejected. See
[the payments section](#a-module-of-a-real-app-payments-refunds).

Numbers for every try are in [results.md](results.md). How to rerun it is in
[README.md](README.md).

## What was done

Three small, real modules from vibecheck itself, copied at `c18f970`:

| Module | What it does | Original size |
| --- | --- | --- |
| `time` | turns milliseconds into an RFC 3339 timestamp | 39 lines |
| `numstat` | parses `git diff --numstat` output into the bundle's change record | 59 lines |
| `config` | parses and bounds-checks `vibecheck.toml` | 381 lines |

The sample apps meant for `examples/` were not on main when this ran (Nov 28),
so none are included. Adding one is a directory under `subjects/`.

For each module:

1. **Claims, round 1 (`v1`)** are what vibecheck says about the module today:
   its doc comments and its unit tests, turned into one claim each in the
   contract's `claims.toml` shape.
2. The function bodies were deleted. A fresh agent (Claude Opus 5.5, an Amp
   subagent) got only the empty module, its public types and signatures, the
   claims, and the claims' tests. It was told to make them pass and write what
   it would ship. 4 tries per module.
3. Each result was judged two ways: did every claim hold, and did it behave
   like the original on 20,000 generated inputs (edge cases, limits plus or
   minus one, malformed input)? Different error wording was allowed, because
   no claim fixes it.
4. **Round 2 (`v2`)** added a claim for every difference found in round 1,
   and for config, every other rule the original enforces that nothing had
   tested. Then 4 more tries with sentences and tests, and 3 with **only the
   sentences**.

## Results

| Module | Claims | Given | Accepted | Accepted but behaves differently |
| --- | --- | --- | --- | --- |
| time | 3 (today's) | sentences + tests | 4 of 4 | 0 |
| time | 3 (today's) | sentences only | 3 of 3 | 0 |
| numstat | 5 (today's) | sentences + tests | 4 of 4 | **4** |
| numstat | 13 | sentences + tests | 4 of 4 | 0 |
| numstat | 13 | sentences only | 3 of 3 | 0 |
| config | 9 (today's) | sentences + tests | 4 of 4 | **4** |
| config | 22 | sentences + tests | 4 of 4 | 0 |
| config | 22 | sentences only | 0 of 3 | (rejected, correctly) |

"Accepted" means the claims' evidence would have let it through. The gap we
were asked to measure is the last column with today's claims: **8 of 8 for the
two modules with real rules**.

## What the gaps were

The round-1 regenerations were not sloppy. Each agent said where the claims
left it free and made a careful choice. The choices were just different
from the original's, and nobody had written them down:

- **numstat:** all four rejected output the original accepts: a lone NUL,
  empty records, and a count of `-` next to a number. Three also rejected
  output that doesn't end in NUL. Together that's 17 to 19% of the inputs.
  All four were stricter than the original.
- **config:** all four *accepted* files the original rejects, in 1.7 to 3.6%
  of inputs. Some of these matter:
  - a `[runs]` table without `full_results` quietly became "don't push
    logs". The original refuses it on purpose ("whether logs leave the
    machine is a choice, not a default"), but only a code comment said so.
  - cache directories named `.git` or `x/.git/y`, or nested inside each
    other. vibecheck moves cache directories in and out of the worktree
    whole, so these are not harmless.
  - check ids like `Tests`, `-x`, `_x` and env var names like `1A`.
  - two of four made `setup_log_path(0)` give `logs/setup/0.log`, not
    `logs/setup/1.log`. The claim said steps are numbered from 1 but not what
    the function's argument means.

  Every one of these is a looser gate, which is the direction a false pass
  comes from.
- **time** had no gap. Its output format is fixed to the character, the three
  claims include the edges (year 9999, a century leap day), and there is
  essentially one standard way to write it. All seven agents picked that
  standard method, the same one the original uses.

## Regenerating found two real bugs in the original

Writing the numstat round-2 claims turned up two things the original gets
wrong, and every regeneration got right:

- A count that overflows a 64-bit number **crashes** it (229 of the 20,000
  inputs). In release builds vibecheck aborts on overflow, so that's an abort,
  not an error.
- It accepts `+3` as a count, because Rust's number parser allows a leading
  `+`.

Real git output will almost never trigger either one. Round 2 compares new
code against the original with just these two lines fixed
(`subjects/numstat/claims/v2/reference.rs`). The core thread has since fixed
both in `crates/vibecheck-core/src/change.rs` (e07f4e9), each with a claim in
the root `claims.toml` whose test failed on the old code.

## What it shows about how complete claims need to be

1. **Today's claims describe what the code does in the cases someone thought
   to test, not what it must refuse.** Every gap was about input that should be
   rejected, or input at the edge of a rule. The happy path was always
   covered.
2. **One rule per claim is not enough. A claim needs both sides of its
   boundary.** "Check ids can't leave the logs directory" passed code that
   allowed `Tests` and `-x` as ids. The round-2 claims that closed gaps each name a limit, the last
   value that is allowed, and the first that isn't.
3. **Comments are claims nobody checks.** The most important config gap
   (`full_results`) was written down in the original, as a comment.
   Regeneration deletes comments. Anything a comment says must hold belongs
   in `claims.toml`.
4. **The test is part of the claim.** With sentences only, config failed 6 of
   22 claims in all three tries. The sentences never said what the file looks
   like, because round 1 kept that in its test as an example file. All three
   agents had to guess the layout: they put `cache_dirs` in the wrong table
   and accepted a misspelled `[[checks]]`. The contract
   already hashes the test into the claim's identity, which is right. Example
   data inside a test is spec.
5. **Claims grow faster than code.** To pin down config, its claims went from
   9 to 22 and their tests from 115 to 370 lines, about as long as the code
   (381). numstat's went from 5 to 13 claims and 40 to 116 lines of tests,
   twice the code. If claims are what you own, this is the price.
6. **Passing claims is not evidence that behavior didn't change. Comparing
   with the previous version is.** Every gap here showed up only by running
   old and new code side by side on many inputs, never from the claims. That's
   the contract's draft `comparison` evidence, and this tool produces bodies in
   that shape. A comparison sees only what it calls, though: the zero- versus
   one-based mistake went unseen until the comparison also called
   `setup_log_path`, not just `parse`.

A workable test for "these claims are complete enough": regenerate the module
N times from the claims. Compare each try that passes against the current
code. The claims cover the module when no accepted try differs anywhere
outside declared differences such as error wording. We reached that for
numstat and config with N = 4 to 7. That's a small N.

## A module of a real app: payments refunds

`Payments.Refunds` from the payments sample app (`examples/payments` at
`06ddd0b`) is 46 lines of Elixir. It takes partial refunds of a charge in the
charge's own currency, refuses any that would take the refunds past the
charge, locks the charge row so two refunds at once can't both pass, and
posts the money back through the ledger. The agents got the whole app with
that module emptied, minus its docs and experiment notes.

Round 1 used the app's own four claims that cover refunds, unchanged. The
comparison runs 2,000 generated sequences of charges, refunds and listings
(odd amounts, wrong decimal places, unknown charges, extra fields in the
request) with the original and with the new code, and compares every result
and every row left in the database.

| Claims | Given | Accepted | Accepted but behaves differently |
| --- | --- | --- | --- |
| 4 (the app's) | sentences + tests | 4 of 4 | 0 |
| 4 (the app's) | sentences only | 3 of 3 | **3** |
| 6 | sentences + tests | 2 of 2 | 0 |
| 6 | sentences only | 2 of 3 | 0 (the third was rejected, correctly) |

**What differed.** All three sentences-only rewrites added the same rule:
a refund request that names a currency other than the charge's is refused
(`currency_mismatch`). The original ignores any field but the amount. That
changed the result in 10% of sequences: a refund the original makes was
refused, and when a request had two problems, the reported reason changed.
Every claim still held, because no claim mentions extra fields.

The new rule is arguably *better*. Choosing between them is a product
decision, and this is where it surfaced. For the experiment, round 2 pinned
the original's behavior with two claims:

- `refund-reads-only-its-amount`: anything in the request but the amount,
  such as a currency, is ignored.
- `refund-errors-in-order`: a refused refund writes nothing, and its reason
  is checked in a fixed order (unknown charge, then a bad amount, then over
  the limit).

In round 2, one sentences-only rewrite accepted an amount given as `amount:`
rather than `"amount"`, and the new claim rejected it.

**Why the app was easier than vibecheck's own modules.** The rewrites with
tests were nearly the same program as the original, and as each other. The
module is mostly glue between pieces whose rules live elsewhere: the money
parser decides which amounts are valid, the ledger decides how money moves,
and the database refuses an over-refund even if the code doesn't. A thin
module surrounded by well-specified code leaves little to choose. The
choices that were left were at its edge, in what it does with input nobody
described.

**A wrong test beats a right sentence.** My first round-2 test had a
mistake: it expected `amount_too_large` for a 14-digit amount, where the
app's money parser says `invalid_amount`. Both rewrites given that test
followed it. They added their own length check, overriding the parser and
contradicting the claim's sentence ("the reason Money.parse gives"). Once
the test was fixed, the claims rejected both. An agent treats the test as
the spec, so a claim's test needs the same review as its sentence.

**Deliberate bugs.** The payments thread's six deliberate refund bugs
(`examples/payments/experiment/mutants.py`), judged the same way:

| Bug | Claims that fail | Comparison |
| --- | --- | --- |
| no refund limit | 2 of 4 | differs in 59% of sequences |
| limit off by one | 2 of 4 | differs in 30% |
| amount read in USD, not the charge's currency | 4 of 4 | differs in 45% |
| refunded amount never updated | 3 of 4 | differs in 87% |
| no row lock | 1 of 4 | **no difference** |
| refunded amount set instead of added | 0 of 4 | no difference |

The comparison never sends two refunds at once, so it can't see a missing
lock. A claim's test does. The last bug changes nothing while the row lock
is there, so neither should notice it. Comparison and claims catch different
things, and neither is enough alone.

## Limits, said plainly

- Three pure modules from vibecheck and one database-backed module of a
  sample app. No UI. The comparison of the app module runs one call at a time,
  so it says nothing about concurrency.
- One model. Different models may make different free choices, likely more
  of them.
- The agents were kept to their directory by instruction, not by a sandbox.
  Their code sometimes shares lines with the original (up to 55% for `time`,
  44% for one numstat try). We read that as the same standard algorithm and
  the same obvious Rust idioms, not copying, but it isn't proven.
- "Behaves the same" means the same on the inputs our generators make. A
  difference no generator reaches is invisible. The generators were written
  by the same person who wrote round 2, so round 2 may fit them. The fresh
  round-2 regenerations are the honest test, and they are only 11 accepted
  tries.
- Error wording was treated as free. If callers parse error text, that's
  another gap.

## What changed in the contract

The core thread adopted most of this in contract 3 (Nov 28):

- `comparison` is now a full kind of evidence. Its body records `inputs`,
  `called` (the functions it exercised), and each difference with its
  `category`. `regen.py` writes that shape.
- A claim lists the kinds of difference it allows in
  `[claim.compare] declared = ["error_text"]`. That list is part of the
  claim's identity, so changing it is flagged.
- Comparison evidence always says it proves nothing about code the
  comparison did not call.
- A "regenerated" strength was not adopted. It stays an experiment, because
  it measures the claims rather than whether a claim holds.
