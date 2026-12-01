# A green check on GitHub

Your agent runs vibecheck on its own machine before it pushes. vibecheck commits a
signed record of that run beside the code. This GitHub workflow re-checks that
record on GitHub and shows a green check when it holds. It does **not** run your
tests again, so it costs seconds, not a CI run.

It is a shared record, not a cop. Central CI and human review can't keep up with
agents. The check lets anyone on GitHub see, commit by commit, which code
vibecheck passed and which it didn't.

## Add it

Copy [`github/vibecheck.yml`](../github/vibecheck.yml) to
`.github/workflows/vibecheck.yml` and commit it. Then run `vibecheck` as usual
and push its record commit too. Nothing else is needed: no keys, no
secrets, no account.

Or paste this into your agent:

```text copy Copy Prompt
Add vibecheck's GitHub check to this repo. Copy
https://raw.githubusercontent.com/heimann/vibecheck-cli/main/github/vibecheck.yml
to .github/workflows/vibecheck.yml unchanged, commit it, run `vibecheck`
(it commits its record), and push both commits when you next push. Don't
remove or change any other CI. Tell me in a sentence what you did.
```

The first run builds vibecheck, which takes about two minutes. After that it
comes from GitHub's cache.

## What green means, exactly

Green means all of these are true:

- the commit (or the code under its record commit) has a vibecheck run that
  **passed**, and it is the latest run on that code;
- the run's signature matches its contents, so the record was not edited
  after it was signed;
- each check's log matches the hash in the record;
- the record covers **exactly this commit's files**. A record for any other
  code doesn't count, not even one a single line away.

It goes red when there is no run, when the run failed, when the record is for
different code, or when the record or a log was edited.

## What green does not mean

Be clear about this with anyone who reads the check:

- **It does not show who ran it.** The record is signed by a key on whatever
  machine ran vibecheck. Anyone can make a key, run vibecheck, and sign. With
  nothing set, the free check shows "a signed passing run for this exact
  code", and nothing about whose. The status on the commit gives the key's
  id, so you can see when it changes.
- **It does not show the run was honest.** Whoever holds the key could write a
  passing record without running anything. The signature shows the record is
  intact, not that the tests really ran.
- **It does not show the tests are good,** or that the agent's machine was set
  up like CI.

To narrow the first point:

- **A team with a team server:** use the team server check below, with your
  team set. Only runs your team sent go green, whichever machine an agent ran
  on, so new agent machines need no key steps.
- **One person, no server:** set the repository variable
  `VIBECHECK_TRUSTED_KEYS` to the public keys you accept (one per line;
  `vibecheck init` prints a machine's key). Then only runs signed by one of
  those keys go green. Every new machine makes a new key, so this breaks each
  time an agent runs somewhere new: its runs go red until its key is added.
  Don't use it for agents that come and go.

## The team server check

The team server keeps every record. `vibecheck submit` sends it a run. It checks
the signature, recomputes the result from the logs, and countersigns the run
with its own key, which no agent holds. It keeps every run in a log that can
only be added to.

Set these repository variables and the check also asks the team server about the
exact run that made this code green:

| Variable | What |
|---|---|
| `VIBECHECK_LEDGER` | the team server's address |
| `VIBECHECK_LEDGER_KEY` | the team server's public key (`curl <team server>/v1/key`) |
| `VIBECHECK_LEDGER_TEAM` | your team on the team server. Only runs your team sent count. Set it: without it, a run any team sent counts |

Then green also needs the team server to answer with a receipt for that run's exact
bytes, signed by that key (and sent by that team). No receipt, the wrong key,
another team, or a team server that can't be reached is red. It is off unless
`VIBECHECK_LEDGER` is set. It only reads public receipts, so the workflow needs no
token.

### When the team server is down

If the check can't reach the team server, the check goes **red**, not skipped. The
job log says "Could not reach the team server", and the job's summary shows
what the free check alone says (PASSED when the run itself is fine), so an
outage isn't mistaken for a bad run.

It stays red on purpose. GitHub treats a skipped check as passing when the check
is required, so "skipped" would let changes through just when nothing could
vouch for them.

What to do:

- **Wait and re-run.** Once the team server is back, re-run the failed job (Re-run
  jobs on the run's page). Nothing needs to change in the repo or the run.
- **Need to merge now?** Unset `VIBECHECK_LEDGER` for the repo. The check then
  goes back to the free check only, and green means only what the free check
  shows. Set it again afterwards and re-run, so those commits get the team server's
  check too.

### Other red checks

If the check is red with "vibecheck could not check this commit", vibecheck
itself stopped with an error, and the log shows its own words. Two causes to
check first: a bad `VIBECHECK_TRUSTED_KEYS` value (the error names the line),
and a checkout without file contents. The workflow downloads full history
with file contents on purpose; vibecheck rebuilds the files it ran on, so don't
add `filter: blob:none` to its checkout.

If the check is red with "the team server has not countersigned this run", the
team server is up but never got this run. Send it with `vibecheck submit`, then
re-run the job.

What the team server adds:

- **someone other than the agent saw this exact run, and when.** A record
  can't be made later and dated back, or swapped after the fact. The team server's
  log would not match;
- **with a team set, it came from your team's account,** not from any key on
  the internet;
- **the team server recomputed the result from the logs.**

What it still does not show: that the run wasn't faked by whoever holds the
agent's key before it was sent. A team server that re-runs the checks itself would
close that, and it isn't turned on yet.

## Replacing CI

If vibecheck is now your CI, make the vibecheck check the one things wait on:

- **Merging:** in branch protection or a ruleset, require the `vibecheck`
  check, and remove the old CI jobs from the required checks.
- **Deploys:** a deploy that starts after CI succeeds (`on: workflow_run`)
  should wait on this workflow instead. Name it there and deploy only on
  success:

  ```yaml
  on:
    workflow_run:
      workflows: [vibecheck]
      types: [completed]
      branches: [main]
  jobs:
    deploy:
      if: github.event.workflow_run.conclusion == 'success'
      # deploy github.event.workflow_run.head_sha
  ```

  On a push, the workflow checks the tip, which is vibecheck's record commit
  on top of the code. It has the same files, so deploying that commit
  deploys the code vibecheck ran on.

## Details

- It runs `vibecheck <commit> --offline` (and `--ledger <url>` when set), which
  exits 0 only for PASSED (and COUNTERSIGNED). See [the CLI](cli.md).
- vibecheck records a run in a commit on top of the code it ran on. On a push,
  the workflow also marks that code's commit green, so the check shows on the
  commit people look at. That uses the `statuses: write` permission.
- On pull requests it checks the pull request's own commit, not GitHub's merge
  with main.
- It skips pushes to `vibecheck-runs`, the branch vibecheck's `[runs]`
  setting writes its run log to, which holds no code. If your
  `vibecheck.toml` names another branch, change `branches-ignore` to match.
- The actions it uses are pinned to exact commits, so it passes repos that
  require pinned actions.
- `vibecheck adopt --gate` writes a stricter workflow for gating merges and
  merge queues. It needs `VIBECHECK_TRUSTED_KEYS` and runs claims too. This one is the
  plain check. Use one or the other, not both.
- To update vibecheck, change `VIBECHECK_REV` in the workflow.
