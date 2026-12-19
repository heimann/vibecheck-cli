# The vibecheck CLI

Every command, the config, and exit codes. New here? Start with
[getting started](getting-started.md).

## Build

    cargo build --release --locked -p vibecheck

Needs Rust 1.100.0 (see `rust-toolchain.toml`) and git.

## Usage

    vibecheck [--rerun] [--json] [verify flags]
    vibecheck <commit | jj change | branch> [--base ref] [--json] [--offline]
              [--ledger url [--ledger-team team]]
    vibecheck explain <commit | jj change | branch> [--claim id] [--json]
    vibecheck logs <commit | jj change | branch> <check> [--tail n]
    vibecheck history [branch] [--since YYYY-MM-DD] [--limit n] [--json]
    vibecheck covers <path>... [--at commit] [--json]
    vibecheck decisions [--all]
    vibecheck decisions install
    vibecheck decisions add (--amp current|THREAD:MESSAGE | --issue N | --codex YYYY-MM-DD/SESSION:TURN | --account TEXT) [--claim ID]... [--assumed TEXT [--claim ID]...]...
    vibecheck decisions remove ID [--confirm TOKEN]
    vibecheck init
    vibecheck --version
    vibecheck adopt [--replay n] [--gate] [--json]   from your CI to vibecheck
    vibecheck verify [--base ref] [--head ref] [--out dir] [--session id]
                     [--keep-worktree] [--allow-dirty]
    vibecheck show <record | commit> [--markdown]
    vibecheck validate <record> [--commit ref] [--trusted-key file]...
    vibecheck card [commit]   one card: what the change promises, how each promise was attacked, what isn't shown
    vibecheck claims [commit] [--base ref] [--json]   every claim and whether it holds
    vibecheck gate [commit] [--base ref] [--require self-signed|countersigned|re-run] [--json]
                     is this change ready to ship?
    vibecheck review [--base ref] [--head ref]   break the change on purpose to see if its tests catch it
    vibecheck evidence add <record.json | dir>   check a claim record another tool made, then commit it
    vibecheck evidence retire <dir> --reason why   take a committed record out; flagged for a person
    vibecheck submit [run dir] [--ledger url] [--ledger-key file]... [--wait secs]
                     send the change's run to your team server, and wait for its re-run
    vibecheck login [--server url] [--team team [--create-team]]   sign in, in a browser, to vibecheck.help or your own team server
    vibecheck login [--server url] --team team --github-actions | --github-token
                     an agent signs in with no human step
    vibecheck logout [--server url]
    vibecheck whoami [--server url]   who you are signed in as
    vibecheck token create <label> [--days n] [--read-only]   an agent token for your team
    vibecheck team add <github login>   the team's owner adds a teammate
    vibecheck invite <github login>   lets someone sign in while the team server is invite only
    vibecheck watch <export url> [--environment name] [--every minutes]
                     the team server checks a running app against the claims
    vibecheck watch check [app]   check a watched app now

Every command and option: `vibecheck help all`.

Output is plain text. On a colour terminal, result lines such as PASSED,
FAILED, `[+]` and `[X]` are coloured; with `NO_COLOR` set, or when the output
goes to a pipe or file, nothing is.

Plain `vibecheck` checks what you're on. If this exact code already has
a passing run that re-checks here, it says so and doesn't run again
(`--rerun` forces a run). Otherwise it runs `verify`, comparing against the
first of `main`, `origin/main`, `origin/HEAD`, `master` and `origin/master`
that is not the change itself, and says which. When there is none, it stops
and asks for `--base`; it never compares a change with itself.

`vibecheck <name>` says what is known about a commit, jj change or branch.
It finds every run of that exact tree: on disk, in committed proofs, and
in the results refs (fetched when `[runs] full_results` is set, unless
`--offline`). It re-checks each run the way `validate` does, and prints
one state:

    PASSED                 the latest run passed, and its record checks out here     exit 0
    FAILED                 the latest run on this code failed                         exit 1
    NOT RUN                no run on this exact code                                  exit 5
    RECORDED, NOT CHECKED  only a short note of a run; nothing behind it was checked exit 6
    CAN'T TELL             a record for this code fails its own checks                exit 7

Only PASSED exits 0, so `vibecheck <commit> && merge` is safe. With
`--ledger <url>`, a PASSED run also has to be countersigned: the
team server must return a receipt for that run's exact bytes that checks out
under a key in `~/.config/vibecheck/ledger_keys` (and, with
`--ledger-team`, names that team as its sender). Otherwise it prints NOT
COUNTERSIGNED and exits 8. When the team server also re-ran that run itself,
it says COUNTERSIGNED and RE-RUN; a re-run that got another result prints
RE-RUN DISAGREES and exits 8. A team server it cannot reach is an error, never a
pass. The GitHub check uses this ([docs/github.md](github.md)). One
bad copy of the record makes it CAN'T TELL, even when another copy
checks out. When runs on the same code disagree, the output says so. A
branch reports its tip. That the base moved since the run is a heads-up,
not a failure. Every view ends with what is not proven.

After a passing run, plain `vibecheck` attacks every promise (claim) the
change adds or touches: it runs `vibecheck review` once per code, which
breaks the lines the change added and reruns the promise's test. Then it
prints the change card (`vibecheck card` prints it again). For each promise
the card shows whether it was shown on the old and new code, how many
breaks its test caught and which slipped past, the second reader's opinion
and the old-versus-new comparison when records of them exist (and says
"not run" when they don't), and its state now. Then it counts the other
promises by state, gives the checks and where the time went, lists what
needs a person, and ends with what nothing on the card shows. Every line
comes from a record checked at that commit. The run's exit code is
unchanged; `vibecheck card` exits 1 when a promise of the change is broken.
`--no-card` skips both. `vibecheck claims` says under each claim the day it
was first shown as worded now.

Looked up by vibecheck's own commit (a proof or review on top of a change),
the lookup says so on its first line and names the change, with its author,
on the next; `Why:` points at the change.

`explain` gives one reason per line, with the tail of each failing log.
`--claim` digs into one claim's old-code and new-code runs. `logs` prints
one check's log, from a run that re-checked. `history` lists every change
that landed, and marks the ones with no evidence. `covers` lists the
claims whose `depends_on` or test files include each path.

In a jj repo (colocated with git), jj change ids, bookmarks and `@` work
wherever commits and branches do. Plain `vibecheck` first has jj record
the files on disk, then checks the working-copy commit, or its parent if
it is empty. It refuses when jj leaves a file out, and when jj holds the
commit with unresolved conflicts. The proof then stays in `.vibecheck/out/`
and isn't committed on jj's detached HEAD.

`agent/` has an MCP server and an agent skill built on these commands.

`init` writes a starter `vibecheck.toml` and makes this machine's signing
key in `~/.config/vibecheck/`.

`adopt` moves a repo from its CI to vibecheck. It reads
`.github/workflows/` (and `.gitlab-ci.yml` or `.circleci/config.yml`,
whose results it cannot compare yet), writes a `vibecheck.toml` that runs the same steps,
a starter `claims.toml`, and a section of `AGENTS.md` that tells the
repo's agents how to check a change and write a claim. It then compares
CI's results with vibecheck's on the same commits (`--replay n` runs
vibecheck on CI's recent commits, failures first) and says, job by job,
whether it is mirrored and whether it is safe to switch off: only after
enough runs agree, including a failure both caught, and none disagree.
`--gate` writes a workflow that gates merges, and merge queues, on
vibecheck's evidence instead of running the checks. See `adopt/README.md`.

`verify` checks out `--head` (default `HEAD`) into a fresh worktree, runs
the setup steps and checks from `vibecheck.toml` with a scrubbed
environment, and writes the record (`attestation.json`) and `logs/` to
`.vibecheck/out/<head>/`. The record and logs are then committed on the
current branch. `.vibecheck/` is left out of the attested tree, so that
commit does not change it. Logs holding the value of a variable the checks
were not given are not committed.

`show` prints a record; `--markdown` prints a block for a PR description.

`validate` checks a record's signature, its log hashes, and that it attests
the tree of `--commit` (default `HEAD`). It runs on any machine with the
repo. With `--trusted-key` or a `~/.config/vibecheck/trusted_keys` file,
only those keys and this machine's own are accepted.

Plain `vibecheck submit` sends the run of the change you are on (vibecheck's
own commits, which change nothing outside `.vibecheck/`, skipped) to the team server you signed in to, waits up to 30
minutes for it to run the checks again itself, and commits everything the
team server signed in one commit named for the change. With `--ledger <url>`
it waits only when given `--wait <secs>`. A team server that says, at its
public `GET /v1/rerun`, that it does not re-run checks for this repo is not
waited for: submit ends well with one line saying the run is countersigned,
not re-run. When that answer can't be read, submit waits as before.

`submit` sends a record and its logs to your team server, checks the
countersigned receipt it returns, and saves it as `receipt.json` beside the
bundle. The write token comes from `$VIBECHECK_LEDGER_TOKEN`. The receipt
counts only if its key is pinned with `--ledger-key` or a
`~/.config/vibecheck/ledger_keys` file; otherwise `submit` warns. It exits
0 for a checked receipt, 1 if the team server refused the record or the receipt
does not check out. Then it sends each evidence record the run committed for
that exact commit and tree, with its logs, checks each receipt the same way,
saves it as `receipt.json` beside the record and commits the receipts, so
`claims` and `gate` count those records as countersigned. A record the team server
refuses stays self-signed and is reported; it does not change the exit code.

`vibecheck login` saves the team server's public key to
`~/.config/vibecheck/ledger_keys`, so its countersignatures count with no
step by hand. It takes the key on trust from the team server it signed in to,
and refuses one that did not sign the login's session. While signed in,
`claims` and `gate` read that file when no `--ledger-key` is given, and
plain `vibecheck gate` requires re-run (the team server ran the checks
itself) and says so; `--require` still picks the level. Login also saves
which repos the team server re-runs. When it said it does not re-run this
repo, plain `gate` requires countersigned instead and says "requiring
countersigned, not re-run". A record whose re-run got another result never
counts, at any level. The lookup with `--ledger` says COUNTERSIGNED, not
re-run, for such a repo.

`vibecheck watch <export url>` has the team server watch a running app:
every 5 minutes (`--every`) it fetches the app's signed evidence export and
checks it against `claims.toml` on `main` (`--ref`), and alerts when a claim
breaks. The key it accepts is the one `runtime-keys.toml` lists for the
environment (`--environment`, default production) as committed on that
branch, never the working copy; the team server pins it, so a later edit to
the repo cannot make another key count. An export that needs a token reads
it from `--export-token-file`. Only the team's owner can add a watch.

`vibecheck watch check [<app>]` asks the team server to check a watched app
now, without waiting for the next round: its live-use check, then every
outside check set up for the app. It prints one line per claim, such as
`collection-names-link holds in live use: 24 checks, none failed (20 needed)`
or `signin-page-loads is BROKEN`. The counts come from the signed record and
show only on records that carry them. It exits non-zero when a claim is
broken, a check could not tell or could not run, or no claim was checked.
Any signed-in team member can run it; name the app when the team watches
more than one.

## Local decisions

Run `vibecheck decisions install` once to append instructions to `AGENTS.md`.
Agents that follow them record requests after committing the change, before
verification. There is no background chat reader or Git hook. To try it by hand:

    vibecheck decisions add --amp current --claim find-title --assumed 'Newest first' --claim result-order
    vibecheck decisions add --account 'Let me save a note without a title'
    vibecheck decisions
    vibecheck decisions remove 2

Each `--claim` links a claim at HEAD to the preceding request or assumption.
Leave it out for an unchecked decision. `--issue` uses `gh` to read the title,
body and author directly from the GitHub issue on origin. This identifies the
source, not who typed the words or whether the agent picked the right issue.

`--amp current` uses `AMP_THREAD_ID` and the signed-in `amp threads export`
command. It reads the latest user turn, skipping tool results. For an earlier
request use `--amp T-UUID:MESSAGE_ID` with the numeric `messageId` from the
export. The log saves just the single visible text block, thread ID and message
number. Relays, nonempty message metadata and ambiguous text are refused;
use `--account` instead. A thread link identifies a source, not proof of identity.

For local Codex sessions, `--codex 2026-12-18/019abcde-0000-4000-8000-000000000000:2`
selects the second user message from a session that started on that date.
The CLI reads one matching rollout in `$CODEX_HOME/sessions/YYYY/MM/DD`
(default `~/.codex/sessions`), checks its session ID and working directory
against this repository root, and copies the user event text verbatim. Local
files are editable, so this identifies a source, not a verified identity.
If a source is missing, ambiguous or sensitive, use `--account` with a safe
summary. That always says “Agent’s account”.

Removal previews linked claims, other claims that need them, test files and
related decisions at the current commit. Confirmation retires a claim only
when the logged commit introduced it, its definition and listed tests still
match, and no surviving claim or other active decision needs it. Otherwise
the check stays. Review the list: the CLI only knows links in this clone.
Confirmation commits the retirements in `claims.toml` locally, so subsequent
Vibecheck runs drop those checks. No check retirement means no Git commit.

For Node discovery, start a new dedicated `.test.js`, `.test.jsx`, `.test.ts`
or `.test.tsx` file with `// vibecheck: exclusive result-order` (use the actual
claim ID). List it alone under `files` and name it directly in `run`. Only mark
a file that no other suite imports or calls by name. If introduced with that
claim and still unshared, confirmation renames the file to end in `.retired`
in the same commit. The preview lists every move. Unmarked, shared and other
test files stay in place and may still run independently.

`--all` includes retired entries and full issue bodies. The unsigned log lives
in `vibecheck-decisions.json` in the common Git directory, shared by worktrees
of this clone only. It contains plaintext, is not submitted, and disappears
if you delete the clone. Don't record secrets.

## Claims

    [[claim]]
    id = "archive-keeps-collections"
    says = "Archiving an entry removes it from the inbox but not from its collections."
    required_strength = "shown"

    [claim.test]
    run = "npx vitest run test/archive-keeps-collections.test.ts"
    files = ["test/archive-keeps-collections.test.ts"]
    fails_with = "AssertionError"

vibecheck copies the test file onto the old code and runs it there. It must
fail with the `fails_with` text, not crash. Then it runs on the new code and
must pass. From then on it runs on every change.

## Exit status

    0    every required check passed
    1    a required check failed or timed out; record still written
    2    config or usage error
    3    uncommitted changes and no --allow-dirty
    4    internal error
    130  interrupted

`validate` exits 0 if it accepts the record, 1 if it does not.

## Config

    version = 0
    parallel = 2            # checks at once, 1 to 16; default 1

    [env]
    pass = ["PATH", "HOME"] # everything else is scrubbed
    cache_dirs = ["target"] # kept between runs, never shared with the checkout

    [[setup]]
    run = "cargo fetch --locked"

    [[check]]
    id = "tests"
    kind = "test"
    run = "cargo test --locked"
    required = true
    timeout_secs = 900
    locks = ["db"]          # never runs beside another check with this lock

    [claims]
    parallel = 3            # claim tests at once on the new code, 1 to 16; default 1
    locks = [               # a claim test with a test file matching files holds lock
      { lock = "web", files = ["web/**"] },
    ]

A check's timeout counts from its start, including any time it spends waiting
on a tool's own lock (such as cargo's on `target/`), so give checks that share
one a lock. Old tests of edited claims, and claims on the old code, still run
one at a time.

Unknown keys are errors.

## Limits

The signing key lives on the machine that runs the checks. A record shows
what ran, not that it was not forged, that the tests mean anything, or that
the machine matched CI. Countersigning adds that the team server
saw exactly that record at that time and checked what it lists; it
still does not show the run was not forged.

## Layout

    crates/vibecheck-result  pass/fail decision, proved with Verus
    crates/vibecheck-core    pure core; all effects through src/traits.rs
    crates/vibecheck         CLI and the real implementations
    simulation               vibecheck-sim: evidence from many generated inputs
    runtime                  evidence from the running app (see runtime/README.md)
    behavior                 old versus new on the same inputs; undeclared differences are findings (see behavior/README.md)
    compliance               audit packs for auditors and insurers (see compliance/README.md)
    proofs                   vibecheck-proof: Verus runs as signed evidence
    examples/health          sample health service with a proved core
    agent/                   MCP server and agent skill
    adopt/                   `vibecheck adopt`: from GitHub Actions, GitLab CI or CircleCI to vibecheck (see adopt/README.md)
    gate/                    ships a change only if its claims hold (see gate/README.md)
    docs/spec.md             v0 spec
    docs/proofs.md           what proofs buy and cost, with worked changes

`vibecheck gate` names the change it is about, and lists how many of the
newest review's notes are open. It never counts them: whether a change is
ready comes only from the claims' evidence, so a change may ship with
notes open (dmeh's decision; see gate/README.md). `vibecheck review` names the
change too, and when a finding blocks it, its next line starts `BLOCKS:`.

`vibecheck review --guide <file.json>` signs the reviewing agent's guided
reading of the change into every record the review writes: a `summary` of
why the change matters (at most 400 characters) and 1 to 8 `stops`, each
with a `path` the change touched, `start_line` and `end_line` (1-based, in
the reviewed commit), a `title` (80), a `why` (600) and the `claims` that
cover it (none when nothing does). The review stops, before running
anything, when a stop names a file the change did not touch, lines past
its end, or a claim `claims.toml` does not define, and when the review runs
in the author's own session. The guide never changes an outcome or a
strength; each record lists it under not proven.

When a change is not ready, the gate says why in plain words, one line per
claim in the way, and ends with `next:` lines saying what to do. `--json`
keeps every detail under `reasons`, and the same plain lines under `why`
and `next`.
