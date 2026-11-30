# vibecheck-behavior

Runs the old and the new code on the same inputs, in two clean copies, and
compares what each did. Every difference that no claim in the change declared
is a finding. Differences a claim declared become evidence for that claim.

    cargo build --release --locked -p vibecheck-behavior
    vibecheck-behavior compare --base origin/main [--head HEAD] [--out dir]
        [--config behavior.toml] [--claims claims.toml] [--keep-copies]

## What it does

1. Makes clean git worktrees of `--base` (old) and `--head` (new), runs the
   `[[setup]]` steps in each with a scrubbed environment and its own cache
   directories, so build output never leaks from one version to the other.
2. Gathers inputs, drops duplicates, and writes each one down.
3. Runs the harness on every input, on both versions, `repeat` times (at
   least 2), alternating which version goes first.
4. Records an observation per run: exit status, stdout (JSON or lines),
   stderr if asked, files the run left in its scratch directory, and any file
   it changed in the code itself.
5. Applies the noise rules, finds every path where old and new differ, and
   judges each one.

## How a difference is judged

- **Noisy:** the same version gave different answers on the same input, at
  that path or around it. The tool can't tell whether old and new differ
  there, so it says so. It is never counted as "same" and never as a finding.
- **Declared:** its category is listed in `[claim.compare] declared` of a
  claim that is new or reworded in this change. A claim already at the base
  cannot excuse a new difference, since it says what the code already did.
- **Undeclared:** anything else. That's a finding.

An input that could not run on both versions is "not compared", with the
reason. Inputs that were never run are never reported as the same.

## Exit status

    0  every input was compared fully and nothing undeclared differs
    1  an undeclared difference: a finding
    2  usage or config error
    4  could not run (a setup step failed, an input source failed)
    5  no finding, but some inputs or parts can't tell

## behavior.toml

Read from the new code, or from `--config` for a repo the tool must not
write to (harness and input files are then read beside it). A change to it
since the base is flagged in the report.

    version = 0
    repeat = 2                      # runs per version per input, 2 to 5

    [env]
    pass = ["PATH", "HOME"]         # everything else is scrubbed
    set = { TZ = "UTC" }
    cache_dirs = ["target"]         # one per version, kept between runs

    [[setup]]
    run = "cargo build --release --locked"

    [harness]
    run = "./run-one.sh"
    mode = "each"                   # or "batch"
    files = ["run-one.sh"]          # copied from the new code into the old
    stdout = "json"                 # or "lines"
    stderr = false                  # compare stderr too
    timeout_secs = 60
    called = ["parse_feed/1"]       # entry points, for the evidence record

    [[inputs]]                      # kind: file, command, record, generate
    kind = "generate"
    name = "numbers"
    count = 200
    seed = 1
    template = { n = { int = [0, 1000] }, kind = { pick = ["a", "b"] } }

    [[normalize]]                   # noise you already know about
    path = "stdout.**.created_at"
    action = "mask"                 # ignore, sort, mask
    masks = ["timestamp"]           # timestamp, uuid, hex, base64, digits
    reason = "the clock"            # required; shown to people

    [[category]]                    # what claims can declare
    name = "error_text"
    paths = ["stdout.error"]
    sources = ["bad-input"]         # optional: only inputs from these sources

**Harness modes.** `each` runs one process per input: the input's JSON is on
stdin and in the file `$VIBECHECK_BEHAVIOR_INPUT`, with a fresh
`$VIBECHECK_BEHAVIOR_SCRATCH`. `batch` runs one process per version per
repeat: inputs are JSON lines in `$VIBECHECK_BEHAVIOR_INPUTS`, and it writes
one JSON line per input, in order, to `$VIBECHECK_BEHAVIOR_OUTPUTS`. A batch
that writes the wrong number of lines makes every input "not compared".

**Input sources.** `file` is JSON lines, such as recorded traffic.
`command` prints JSON lines. `record` runs a command, such as the test suite,
that appends JSON lines to `$VIBECHECK_BEHAVIOR_RECORD` as it goes, so the
inputs your tests already use become comparison inputs. `generate` makes
inputs from a template and a seed; generators are `int`, `pick`, `string`,
`array` and `bool`. A source that fails or prints a line that isn't JSON
stops the run: a quietly dropped input would make the run look broader than
it was.

**Paths** name parts of an observation: `stdout.rows.0.href`, with `*` inside
a segment, `**` for any number of segments, and `"..."` for a literal one.
A difference's category is the first `[[category]]` whose paths (and
sources) match, or else its top-level part: `exit`, `stdout`, `stderr`,
`files`, `code_changes`.

## Claims

A claim declares which categories may differ:

    [[claim]]
    id = "threshold"
    says = "Numbers above 600 are big."

    [claim.compare]
    declared = ["label"]

`declared = []` says nothing changes, as for a refactor.

## Output

In `--out` (default `$TMPDIR/vibecheck-behavior/<base>-<head>`):

- `report.md`: plain words, findings first
- `comparison.json`: every input, every difference, how it was judged
- `observations.jsonl`: every run of every input, as observed
- `evidence/<claim>/record.json`: a draft `comparison` evidence record
  (contract 6) for each claim with `[claim.compare]`, with
  `comparison.json` and `observations.jsonl` beside it as its logs. It is
  signed with this machine's vibecheck key (the one `vibecheck init` made),
  so `vibecheck evidence add` can check and store it; with no key it is left
  unsigned, and evidence add refuses it. `inputs`
  counts only inputs compared fully, with no noise; `shown_broadly` needs 100.
  A claim unchanged since the base declares nothing, so its record is broken
  by any difference.

## Recomputing a comparison

The rules live in a library with no OS calls (`vibecheck_behavior`, every
file in `src/` outside `bin/`), so evidence readers can depend on it.
`vibecheck_behavior::judge::recompute(&comparison_json, &observations_text)`
returns the counts (`inputs`, `fully_compared`, `noisy`, `not_compared`,
`with_differences`) and every difference that is not noise, using only the
record's own `repeat`, `normalizers`, `categories` and `sources`. It refuses
logs with an unknown field, a run listed twice, or a run missing. A reader
rejects a record whose stated numbers differ from what it returns.

For a deliberate break that survived review, compare the unbroken commit
with the break as a commit on no branch. The break counts as unnoticed only
with at least 100 inputs compared fully, none noisy, none not compared, and
no differences.

## What it does not show

Behavior on inputs that weren't run, or of code the harness doesn't call;
that any input reached the changed code (each generator's template is quoted
in the record, so a reader sees what the inputs looked like).
That the harness, which comes from the new code, drives the old code the way
it was used before. That the environment was hermetic: both copies share the
machine, its toolchain and its network. What the noise rules hide.
