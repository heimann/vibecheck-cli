# Regeneration experiment

Tests the idea that claims, not code, are what a repo should own: delete a
module, have an agent rewrite it from its claims alone, and see whether the
claims' evidence decides if the new code is acceptable.

What it found is in [FINDINGS.md](FINDINGS.md). The raw numbers are in
[results.md](results.md).

## How it works

For each module under `subjects/`:

- `reference.rs` is the original code, copied from vibecheck at the commit in
  `subject.toml`, with its unit tests removed (they became claims).
- `interface.rs` is the same module with every function body deleted. Its
  public types, signatures, and constants stay: they are part of what the
  regenerating agent is told.
- `claims/<round>/claims.toml` holds the claims, in the claims contract's
  `claims.toml` shape, and `claims/<round>/claims.rs` their tests, one test
  per claim. Round `v1` is what vibecheck has today (its doc comments and unit
  tests). Later rounds add claims for what earlier rounds missed.
- `claims/<round>/reference.rs`, when present, is the original with the fixes
  that round's claims forced, because the original broke a claim.
- `compare.rs` generates inputs (deterministic, 20,000 by default) and calls
  the module's public functions on them.

`regen.py prepare` writes a crate holding only the interface, the claims,
and (unless `--sentences-only`) the claims' tests. An agent fills in the
bodies there. `regen.py record` then:

1. runs every round's claims against the new code, and
2. runs the original and the new code side by side on the generated inputs
   (`tool/driver.rs`) and sorts each difference: both reject with different
   wording (allowed: no claim fixes error text), different results, new code
   accepts what the original rejects, new code rejects what the original
   accepts, and either one crashing where the other doesn't.

It keeps the new code and the judgment under `runs/`, plus a
`comparison.json` in the shape of the contract's `comparison` evidence body
(contract 3). Those are large, so git ignores them; `rejudge` rewrites them.

## Modules of an app

`subjects/refunds` is `Payments.Refunds` from the payments sample app in
`examples/payments`. Its `subject.toml` says `kind = "mix"`. Everything else
works the same way, with these differences (`mixsubject.py`):

- The app is taken from git at `source_commit`, so later changes to it don't
  move the experiment. The agent gets the whole app except the module, the
  files in `withhold` (docs and experiment notes that describe the code, and
  tests that aren't a claim's), and the app's own compiled code.
- A claim's test is its own `run` command from `claims.toml`, run in a copy
  of the app. Its files are under `claims/<round>/files/`.
- `compare_test.exs` runs generated sequences of charges, refunds and
  listings, once with the original and once with the new module, and
  records every call's result and every row left behind. Two runs never
  send refunds at the same time, so the comparison can't see a missing
  lock; the claims test that.
- Needs Elixir 1.18 on OTP 27 and Postgres on localhost (postgres/postgres).
  Every run gets its own database through `MIX_TEST_PARTITION`.

## Running it

Needs the repo's Rust toolchain and Python 3.11+, and for `refunds` also Elixir and Postgres.

```sh
cd experiments/regenerate
python3 regen.py selftest                 # each round's original holds its claims and matches itself
python3 regen.py prepare numstat v2 /tmp/try-1
# ... an agent writes /tmp/try-1/src/lib.rs, seeing only that directory ...
python3 regen.py record numstat v2 full /tmp/try-1/src/lib.rs
python3 regen.py rejudge                  # after adding a round of claims
python3 regen.py report                   # rewrites results.md
```

The agents in `runs/` were Amp subagents (Claude Opus 5.5), each started fresh,
told to stay inside its directory, and given the prompt in FINDINGS.md.

## Adding a module

Make `subjects/<name>/` with `subject.toml` (source, commit, Cargo
dependency lines, and `called`: the public functions `compare.rs` calls), `reference.rs`, `interface.rs`, `compare.rs` (an `Input`
type, `inputs(n)`, `show`, and a `run!` macro that calls the module), and
`claims/v1/`. Run `selftest`. The comparison sees only the functions
`compare.rs` calls, so call every public one.
