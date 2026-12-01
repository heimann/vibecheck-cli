# vibecheck adopt

From a repo's CI to vibecheck, in one command, with evidence for each step.

    vibecheck adopt [--replay <n>] [--replay-commit <sha>]... [--replay-again]
                    [--need <n>] [--runs <n>]
                    [--repo <owner/name>]
                    [--main <branch>] [--matrix <key=value>]...
                    [--gate [--vibecheck-rev <commit>]] [--no-github] [--json]

Run it in the repo. It:

1. **Reads `.github/workflows/`, `.gitlab-ci.yml` and `.circleci/config.yml`**
   and turns each job's steps into vibecheck
   setup steps and checks. Every CI step gets exactly one of these fates,
   and the report says which:
   - runs the same command under vibecheck (with the step's variables,
     working directory, and bash where CI used bash; `CI=true`, as GitHub sets
     it, once for every step in `[env] set`; verify gives each run a global git
     config of its own, copied from this machine's, so a CI script that sets the
     git identity globally sets it for that run only). A step that feeds a
     here-document to a repo script, as `exec ./scripts/ci/run-parallel.sh 4
     <<'CHECKS'`, becomes one check per line when the script runs each line
     it reads (taking off a `name: ` label when it does); a script adopt
     cannot follow is named in one line. `$GITHUB_WORKSPACE` is the run's
     checkout and `$RUNNER_TEMP` a directory in the run's own git directory;
   - assumed of this machine: toolchain installs, `sudo` and `apt-get`
     steps, a repo script the step runs that only sets up CI's machine (such
     as starting its database), and a step that only hands values to CI's
     setup actions through `$GITHUB_OUTPUT`;
   - left out because it decides nothing: checkout of the change (vibecheck
     uses a clean worktree), caches, uploads. A checkout of other code (another
     repository, another `ref:`, or a copy at `path:`) makes the job not
     mirrored, with every step after it, since vibecheck runs every step on
     the change;
   - files an earlier job left: vibecheck runs its checks one at a time in
     one checkout, in the CI file's job order, so a job listed earlier has
     already made them there. CircleCI's `attach_workspace` at the checkout,
     of files that the jobs it `requires` persist from inside the checkout,
     and GitHub's `actions/download-artifact` of a named artifact into the
     very folder a job it `needs` uploaded (GitHub unpacks a folder's
     contents where they are downloaded, so only then are CI's files where
     vibecheck's run has them), become a check that the files are there. A
     run where that check failed is not compared. Any other workspace or
     artifact, or one made by a job listed later, is not translated, and
     neither is any step after it;
   - taken from this machine: toolchain setup (`actions/setup-node` and the
     like; a pinned node, python or go version becomes a check that this
     machine has it), `sudo` installs, service containers;
   - **not translated**, with the reason: third-party actions, secrets,
     `${{ }}` only GitHub can fill in, `$GITHUB_ENV`. A job with such a step
     is NOT MIRRORED and is never called safe to switch off.

   In `${{ }}`, adopt fills in matrix values, `env.`, a local action's
   inputs, quoted text, `||`, `&&` and `format()`; a key a matrix
   `include` entry lacks reads as null, as on GitHub. Anything else is not
   translated.

   Local composite actions (`uses: ./...`) are read and inlined. Matrix jobs
   run one combination, the first unless `--matrix key=value` picks another;
   the others stay in CI. Releases (tag pushes), schedules and deploys
   (`environment:`) stay in CI.

   **GitLab CI**: `extends`, anchors, merge keys (`<<: *a`), `!reference`
   and `spec: inputs` defaults are read; `before_script` and `script` become
   steps, `after_script` one CI ignores the result of; `parallel: matrix`
   is one combination per entry, passed as variables. Manual, delayed and
   tag- or schedule-only jobs, jobs in a deploy, release or publish stage,
   and `environment:` deploys, stay in CI. A
   step that uses a variable only GitLab provides (`$CI_*`, `$GITLAB_*`),
   or a variable built from other variables, is not translated. Files the
   repo includes (`include: local:`, and what they include) are merged in
   as GitLab merges them; templates, other projects', remote files and
   components are not read, and child pipelines (`trigger:`) are not
   either, and the report names each.

   **CircleCI**: built-in steps (checkout, caches, artifacts), reusable
   `commands` with their `<< parameters.x >>`, steps parameters (the steps
   the workflow entry or command use gives, else the default), executors,
   and workflow filters are read. Jobs behind an approval, tag-only jobs,
   scheduled workflows, no-op jobs and jobs given a `context` (CircleCI's
   stored secrets, as releases use) stay in CI. Orb commands,
   `<< pipeline.* >>`, `attach_workspace` other than the case above, and
   `$BASH_ENV` beyond a tool install that extends `PATH` are not translated.

   Past results are read from all three: GitHub's through `gh`, and a
   public GitLab project's pipelines and CircleCI project's workflows
   through their APIs with no token (`curl`). GitLab and CircleCI don't
   number steps as GitHub does, so a failed GitLab job is matched by the
   last command its log shows starting, and a failed CircleCI job by the
   step its API says failed; when that names no single step of the job,
   the failure is not one both caught. GitLab's merge request and merge
   train pipelines are read too: a GitLab pipeline names the commit it
   tested, including the merge commit GitLab made, and a replay fetches and
   runs that exact commit. GitHub's pull request runs are not, since they
   test a merge but name the pull request's own commit.

   CircleCI jobs are compared under the names CircleCI gives them: a
   workflow entry's `name:`, and for a matrix job its name and values
   joined with `-` (`test-linux`); vibecheck runs the first combination. A
   step that only runs a fetched installer and adds a directory to PATH
   through `$BASH_ENV` is taken from this machine; any other `$BASH_ENV`
   use is not translated.
2. **Writes what is missing**, and never replaces a file the repo has:
   `vibecheck.toml` (each step names the CI job and step it came from),
   `claims.toml` with no claims and one example in the repo's own test
   language, a section of `AGENTS.md` telling agents how to check a change
   and write a claim (its test command without CI's partition or shard
   settings, so a claim's test runs whole; between markers; later runs replace only that
   section), and `.vibecheck/` in `.gitignore`. When the repo's own
   `AGENTS.md` already tells agents how to check a change with vibecheck
   (claims, the old-code rule, `--nothing-to-show`, `vibecheck verify`,
   and what never to edit), adopt adds no second copy: it keeps the file
   as it is, or adds only the points it leaves out, and says which. With `--gate`, also
   `.github/workflows/vibecheck.yml` (below).
   When at least two of the repo's top-level `#`-comment files (`.yml`,
   `.toml`, `.sh`, Dockerfile and the like) start with the same license
   header, naming a copyright or an SPDX license, the files adopt writes
   start with it too, so a check that wants a header on every file passes
   them. Without such a header to copy, a replay whose check fails on
   `vibecheck.toml` says so instead of counting.
   On a replay of older code, adopt leaves out a failed check whose result
   can't speak for that code, and compares the rest of the run: one that
   reads data from outside the code, such as today's security advisories
   (`mix hex.audit`, `npm audit`, `cargo audit` and the like; mark any other
   `kind = "time-dependent"` in `vibecheck.toml`), one that now runs more
   than CI's step ran at that commit, and one that failed on a database
   table or column newer code shaped on this machine. When CI failed at
   such a step, the run is not compared. The report says what it left out.
3. **Compares CI and vibecheck on the same code.** It reads CI's push and
   merge-queue runs with the GitHub CLI (`gh`). Pull request runs are left
   out: CI tests their merge with the base, not their own code. For each
   run whose exact code vibecheck also ran (a committed proof, or a replay),
   it compares each job, step by step. A CI step counts as run by vibecheck
   when a vibecheck step is the command adopt wrote, or contains CI's script
   as a whole command, so a hand-written `vibecheck.toml` works too.
4. **`--replay <n>`** runs vibecheck now on up to `n` of CI's commits that
   have no vibecheck run, CI's failures first (fetching commits from
   deleted branches), each as CI's code plus the committed `vibecheck.toml`
   and nothing else. The signed results, and the `vibecheck.toml` they used,
   are committed under `.vibecheck/adopt/<commit>/`; a later run re-checks
   each one, including that it ran on CI's code plus that file.
   **`--replay-commit <sha>`** replays that commit first, however old: adopt
   asks each CI for its runs of exactly that commit (GitHub's push and merge
   queue runs, GitLab's push and merge request pipelines; CircleCI's API
   can't be asked by commit, so only its recent runs are found). Use it for
   a failure older than the runs read. A replay with the same
   `vibecheck.toml` is kept and not run again; **`--replay-again`** with
   `--replay-commit` redoes the commits it names, such as after resetting a
   test database.
5. **Says, job by job, what to do**, and ends with what is not proven.

### A clean database for each replay

Replays run old code one after another on this machine. Sharing one test
database, old code meets tables newer code made, and its failures there
say nothing about the code. So when vibecheck.toml passes the checks
`PGPORT` or `PGHOST` (libpq's own variables), or a variable holding a
`postgres://` URL, each replay gets an empty PostgreSQL server of its own,
started with this machine's `initdb` and `pg_ctl` (from PATH, or else
from the directory `pg_config --bindir` names, as on Debian), on a free
port, and those variables point at it for that replay only; it is removed
when the replay ends. Its superusers are the user the checks connect as,
`postgres`, and the account adopt runs as, and any password is accepted.
Nothing to set up.

When it can't, the report says so and what to do:

- the checks find the database some other way (the repo's test config
  names its own host and port, or reads a variable vibecheck.toml does not
  pass): add `PGPORT` (and `PGHOST`) to `[env] pass` and have the test
  config read them, or reset the database before each replay and redo it
  with `--replay-commit <sha> --replay-again`. A repo whose checks drop
  and recreate their own database first (`mix ecto.drop`, `dropdb`) needs
  neither, and gets no note;
- neither PATH nor `pg_config` finds `initdb` and `pg_ctl`, or the server
  won't start: that
  replay shares this machine's database, and the note names it;
- the code needs a PostgreSQL extension the `initdb` on PATH lacks (such
  as pgvector): the step fails as a missing tool would, and the run is not
  compared. Put the PostgreSQL that has it (its `pg_config`, or its
  `initdb`) first on PATH;
- other databases (MySQL, Redis, SQLite files outside the repo) are
  shared as before.

## When a CI job is safe to switch off

A job reads `[+] SAFE TO SWITCH OFF` only when all of these hold:

- every step of it is mirrored by today's `vibecheck.toml`;
- at least `--need` runs (default 5) where CI and vibecheck ran the same
  code agree;
- at least one of them is a **failure both caught**: CI failed, and
  vibecheck failed the very step CI failed at. Passing together shows
  nothing about catching a break;
- no compared run disagrees. One run where vibecheck passed and CI failed,
  or the other way, makes it `[X] DISAGREES` and names the commit, both
  results and where each failed.

Otherwise it is `[~] NOT YET` (with the counts), `[ ] NOT MIRRORED` (with
each step and why), or `[-] KEEP IN CI`.

A past run is compared against the job as its workflow was written at that
commit. It is not compared, and the job's lines say how many and why, when
CI's job was cancelled or skipped, or when one of that job's checks has no
vibecheck step that runs it: counting it would say the two agreed on a
step vibecheck never ran. A *setup* step (installing dependencies, or
creating and migrating the test database with `mix ecto.create`,
`ecto.migrate` or `ecto.setup`) that vibecheck did differently, often
inside the repo's own check, neither makes the job NOT MIRRORED nor
stops the comparison, because it cannot make the two agree falsely.

When CI failed at a step that is no check vibecheck runs (setting up its
own machine, building dependencies, starting its database) and vibecheck
passed every check, the run counts neither way: it is not compared, so
neither does it count toward the runs needed, nor does a CI breakdown block
switching the job off for good.

A step that hands a runner script several commands to run side by side
(such as `run-parallel.sh` fed a here-document) is compared command by
command: CI's job log says which failed (`FAILED <name>`), and only those
count as where CI failed. So vibecheck failing the same command is a
failure both caught, vibecheck passing it is a disagreement, and when only
setup commands failed the run counts neither way. When the log can't be
read or names none, every command of the step counts as where CI failed.

Each job's lines end with every run, one line each: the commit, both
results, and whether it agreed, disagreed or why it was not compared
(`runs` in `--json`), so a count can be checked run by run.

A vibecheck run that could not check the code is not compared either,
and never counts as a failure both caught or as a disagreement: when one
of vibecheck.toml's `[[setup]]` steps failed, when a mirrored step could
not start a command (exit 126 or 127, as when an old commit pins no
toolchain and the tool is missing), or when this machine's toolchain is
not the version CI used. A pinned toolchain (node, python, go, elixir)
becomes a version check, including a version the setup action reads from a
file at that commit: `.tool-versions` (setup-beam's `version-file`, and the
others'), `.nvmrc`, `.node-version`, `.python-version`, or `go.mod`'s `go`
line (a `toolchain` line is left to CI's machine). When vibecheck's run has no such check, the
versions its record says the checks' PATH gave decide: the same version
counts, another is not compared, and a tool the record leaves out (as in
runs from before vibecheck recorded them) is not compared either, since its
failures there may be the toolchain's. CI
failing where vibecheck passed stays a disagreement. `--replay` picks only runs where a job vibecheck
can compare passed or failed, CI's failures first.

## Gating merges on vibecheck, with or without a merge queue

`vibecheck adopt --gate` writes `.github/workflows/vibecheck.yml`. It runs
no tests. It installs vibecheck, trusts only the public keys in the
repository variable `VIBECHECK_TRUSTED_KEYS`, and runs
`vibecheck <commit> --offline`, which exits 0 only for PASSED: a
passing run of this exact code whose evidence re-checks there. Once
`claims.toml` has a claim, it also runs `vibecheck gate`.

Then, one job at a time, as each reads SAFE TO SWITCH OFF: delete the job
from its workflow and from the required checks, and require `vibecheck`.

- Without a merge queue, also require branches to be up to date before
  merging, so the code that lands is the code vibecheck ran on.
- With a merge queue, require `vibecheck` for the queue too. The queue
  builds main plus the pull request; that is code vibecheck ran on only when
  the pull request was already on top of main, so it passes then and fails
  otherwise (and for groups of more than one). The author rebases and runs
  `vibecheck verify` again. Nothing that wasn't run is let through.
- Repos that push straight to main (no pull requests) can skip the workflow
  and run `vibecheck` before each push, as `scripts/land.sh` does here.

## Not proven

- that this machine has what CI's machine had: agreeing runs show it did for those commits;
- that vibecheck catches every failure CI would: one shared failure is not all;
- that a check found by its command in a hand-written `vibecheck.toml` runs with CI's variables and services;
- that the key that signed vibecheck's runs was not used to forge them.

## Layout

    src/yaml.rs       the YAML CI files use, with anchors and !reference; refuses other tags
    src/workflow.rs   workflows and local composite actions
    src/other_ci.rs   GitLab CI and CircleCI, read into the same shape
    src/translate.rs  each CI step's fate, and the command vibecheck runs
    src/config.rs     vibecheck.toml, checked with the core's own parser
    src/agents.rs     AGENTS.md section, starter claims.toml, the gate workflow
    src/github.rs     GitHub's Actions API answers
    src/ci_results.rs past results from GitHub, GitLab and CircleCI
    src/compare.rs    side by side, and each job's verdict
    src/run.rs        the command
    src/report.rs     the plain report and `--json` (`vibecheck/adopt/v0`)

Pure like the core: effects go through the core's traits plus `traits::Host`
(GitHub via `gh`, and the git plumbing replays need), implemented in
`crates/vibecheck/src/adopt_host.rs`.
