# simulation: evidence from many generated inputs

A claim can be backed by a property checked over many generated inputs or
simulated runs, rather than one example. `vibecheck-sim` runs the property
suite, records what it ran in its log, and passes only when the run shows
something. The strength a passing run can earn is `shown_broadly` ("it held
across many generated inputs"), never `proved`.

## Use it as a claim's test

```toml
[[claim]]
id = "sim-sort-ordered"
says = "Sorting returns its input in order, for any list of integers."
depends_on = ["src/sort.ts", "test/sort.prop.mjs", "test/sort.sim-regressions.jsonl"]
required_strength = "shown_broadly"

[claim.test]
kind = "simulation"
run = "vibecheck-sim run --cases 1000 --cover 'long>=10%' --expect sort-is-ordered --regressions test/sort.sim-regressions.jsonl -- node test/sort.prop.mjs"
files = ["test/sort.prop.mjs", "test/sort.sim-regressions.jsonl"]
fails_with = "vibecheck-sim: FAIL"
```

Put the regressions file in `depends_on` so that editing it makes earlier
evidence stale. Also add a check that fails when a kept failure is deleted:

```toml
[[check]]
id = "kept-failures"
kind = "simulation"
run = "vibecheck-sim audit test/sort.sim-regressions.jsonl"
required = true
```

`audit` compares with `VIBECHECK_BASE_COMMIT`, which `vibecheck verify` sets,
or with `--base REF`.

## What `run` does

1. Picks the base seed: `--seed N`, or else from the tree being tested, so
   every change explores new inputs and anyone with the commit gets the same
   ones.
2. Runs the command with `VIBECHECK_SIM_SEED`, `VIBECHECK_SIM_CASES`,
   `VIBECHECK_SIM_REGRESSIONS` and `VIBECHECK_SIM_REPORT` set. The runner
   writes its report to that file. The driver copies each report line into
   its log with the prefix `vibecheck-sim-report: `. It prints the runner's own
   output with `  | ` in front, so a runner can't forge report lines.
3. Reruns the suite with the same seed and fewer cases, and checks that it
   generated exactly the same inputs: the digest at that many cases must
   match. A run whose inputs can't be reproduced can't have its failures
   replayed by anyone else.
4. Keeps every new failure in `--save FILE` if given, or in the first
   `--regressions` file when `VIBECHECK_SIM_KEEP=1`. Commit that file, and
   the failure is replayed on every later run. Otherwise it leaves the files
   alone and says how many new failures it found: a claim's run must not
   change tracked files, or `vibecheck review` cannot tell what caught a
   break. The log still has them, so `vibecheck-sim keep LOG FILE` adds them
   to FILE later, including from a verify bundle's log
   (`vibecheck logs <commit> <claim>`).
5. Prints the cases, seeds and labels for each property. Only if the run holds,
   it ends with `vibecheck-inputs: N`, where N is the passing cases summed over
   properties, with discarded cases left out.

A run fails when:

- no property ran (for example, a test filter that matches nothing)
- an `--expect`ed property did not run
- a property passed fewer than `--min-cases` (default 100)
- more than `--max-discard` percent (default 50) of a property's inputs were
  thrown away
- a `--cover` rule (`label>=N` or `label>=N%`) is short
- a property ran with a seed other than the one derived from the base seed
- a kept failure was not replayed, was discarded, or fails again
- any case failed (its shrunk input is in the log)
- the command failed without reporting a failing case
- the same-seed rerun didn't happen or generated different inputs

`vibecheck-sim summarize LOG` prints `{inputs, report}` from a log alone. That
is the `body.report` of a `simulation` evidence record (contract revision 5).
Readers recompute it with the pure `vibecheck_sim::judge::summarize` and reject
a record that differs.

## Runners

All three runners write the same report and derive seeds and hashes the same
way. Each one's tests check this against values computed with `sha256sum`.

- **Rust**: `vibecheck_sim::host::check("name", |g| { ... })` in a `#[test]`.
  `g.u64_in`, `g.i64_in`, `g.bool`, `g.pick` and `g.vec` draw the input.
  `g.fault("disk-full", 50)` injects a fault 5% of the time and labels the
  case. `g.label` counts it for coverage, `g.note` says how to show the input,
  and `g.assume(cond)?` discards it. Every draw is recorded on a tape, and a
  list puts a "one more" flag before each item. Shrinking edits the tape in
  sweeps that keep every edit that still fails: it deletes blocks of choices
  (so whole list items), tries 0 for each number and then searches for the
  smallest that fails, and moves larger numbers later. This also removes
  faults the failure doesn't need.
  A kept failure is its tape.
- **TypeScript / fast-check** (`adapters/fast-check`):
  `await check('name', arbitrary, predicate)` and `label('x')`. fast-check
  does the shrinking. A kept failure is its seed and path, and replay checks
  that it still builds the same input.
- **Elixir / StreamData** (`adapters/stream_data`):
  `VibecheckSim.check("name", data, fn v -> ... end)` and
  `VibecheckSim.label("x")`. StreamData does the shrinking. A kept failure is
  the shrunk term itself.

Outside the driver, each runs as an ordinary test with seed 0 and 100 cases.

## The report format

JSON lines, schema `vibecheck/sim-report/v1`. For each property, in order:

```json
{"t":"start","property":"p","runner":"vibecheck-sim-rust","seed":"2093538383","cases":2000}
{"t":"regression","property":"p","id":"ad8e9594320d8642","outcome":"pass"}
{"t":"failure","property":"p","seed":"…","case":33,"input":"…","shrinks":12,"replay":{…},"message":"…"}
{"t":"end","property":"p","passed":2000,"discarded":0,"failed":0,"labels":{"fault:Crash":122},"digest":"<hex>","checkpoints":{"1":"<hex>","10":"<hex>","100":"<hex>","1000":"<hex>"}}
```

- A property's seed is the first 8 hex digits of `sha256("<base seed>:<name>")`,
  read as a 32-bit number.
- `digest` is a chain over every case that reached the property:
  `sha256(prev + "\n" + rendered input)`, starting from
  `sha256("vibecheck-sim/v1")`. `checkpoints` hold the chain at 1, 10, 100, …
  cases.
- A regression id is the first 16 hex digits of
  `sha256(property + "\n" + canonical JSON of replay)`. A regressions file
  holds one `{property, id, replay, input, message, seed}` per line, and its
  ids are checked when it is read.

## On vibecheck itself

`scripts/verify-invariants.sh` runs vibecheck's own simulator as a property.
Each case is one simulator seed, with faults injected, checked against
invariants 1 to 6 of the spec. A run uses 2000 seeds and must reach every
fault and every exit code. Seeds kept in `vibecheck.sim-regressions.jsonl` are
replayed on every run. The first one was found by a planted bug, where a check
that timed out was recorded as passing. The bug broke invariant 4, and the
seed shrank to the scenario that shows it.

## On the sample apps

- `examples/health/sim`: random sequences of up to 60 store operations,
  checked step by step against a plain model written from the claims'
  sentences, 2000 sequences per run (`run.sh`). Seven planted bugs in the
  proved store (cargo builds it without running the proof) were all caught,
  each shrunk to 1 to 4 steps, such as `Grant(1, 1); Grant(1, 2)` for consent
  that ignored which clinician it was for.
- `examples/payments/test/properties`: four StreamData properties at the
  amount and refund limits and under concurrency with killed callers; see
  their README.

## What this does not show

- that the generated inputs are the ones that matter (labels and `--cover`
  make the reach visible, but don't prove it is enough)
- that the property says what the claim's sentence says
- that the environment was hermetic
