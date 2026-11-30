# Getting started

Paste this into your coding agent, in your project:

```text copy Copy Prompt
Put vibecheck on this project.

What it is: vibecheck is a shared record of what holds in this repo. It runs the project's checks (tests, lint, and so on) on a clean copy of each commit and commits a signed record of what ran and what passed beside the code. Every agent and person on the project works from that record: anyone can re-check it, so nobody has to take "tests pass" on trust. It also keeps the project's claims: plain sentences about what the code does, each with a test, checked again on every change. There is no account or server to set up; adopt only reads the project's public CI results, through `gh` if it is installed.

1. Install it, unless `vibecheck --version` already works:
   cargo install --locked --git https://github.com/heimann/vibecheck-cli vibecheck
   (needs Rust 1.100 or newer; with rustup: `rustup toolchain install stable`).

2. In the repo root, with everything committed, run `vibecheck adopt`. It reads the CI config (GitHub Actions, GitLab CI or CircleCI) and writes vibecheck.toml (the checks, from CI), claims.toml (the project's claims, empty for now) and a section of AGENTS.md telling agents how to check a change. It never replaces a file the repo already has. If vibecheck.toml already exists, the project is set up: skip to step 4.
   - No CI: adopt says so. Replace the placeholder check in vibecheck.toml with the commands this project really uses to test and lint (look in the README, package.json, Makefile, mix.exs, pyproject.toml and so on).
   - CI tests several versions (a matrix): vibecheck runs one. If adopt warns that its version checks ask for different versions, delete what it wrote and rerun with `--matrix <key>=<value>`, such as `--matrix go-version=1.21`.

3. Read vibecheck.toml. Each check runs in a fresh clean copy of the commit, so it has no installed dependencies: installs (`npm ci`, `mix deps.get`, `uv sync`) belong in a [[setup]] step. Only PATH and HOME (and what [env] pass lists) reach the checks. Every check should be something the project already runs. If a check needs a tool or a version this machine lacks, install it, and make it stick for later shells (mise, nvm, asdf, or a line in the shell profile). Never drop or weaken a check to get a pass. If a check truly cannot run here (it needs secrets, a cloud service, or is a deploy), take it out and tell me why.

4. Commit, then run:
   vibecheck --nothing-to-show "adds vibecheck"
   (Adding vibecheck changes no behavior, so there is no claim to show; the reason says so.) It compares against main, or master, or their origin copies, and says which. If it says there is nothing to compare with, pass `--base <the last commit before you added vibecheck>`. It commits its record as a `vibecheck: pass for ...` or `vibecheck: fail for ...` commit; leave those in history. If it fails, `vibecheck explain HEAD` says why, and `vibecheck logs HEAD <check>` prints a check's log. A check that rewrites tracked files, such as a formatter that fixes files, fails the run: fix the files it changes and commit. If a check failed for a reason outside the code, such as a timing test on a busy machine, run `vibecheck` again unchanged; it will call that check possibly flaky, so tell me. Otherwise fix, commit, and run `vibecheck` again until it passes or you need me.

5. Fit it to how we ship:
   - We push straight to main: run `vibecheck` before every push, and push its record commit too.
   - We use pull requests: run `vibecheck` before pushing a branch. Keep CI as it is. Later, `vibecheck adopt --replay 5` compares vibecheck with CI on past commits and says, job by job, when a CI job is safe to switch off.
   From now on, a change that makes the code do something new adds a claim to claims.toml: one plain sentence and a test, in its own file, that fails on the old code and passes on the new. A change with nothing to show (a refactor, docs) passes `--nothing-to-show "<why>"` instead. The AGENTS.md section says how.

6. Don't push, change CI, or sign in anywhere. When done, tell me in a few plain sentences: which checks run, anything left out and why, what you installed, the result of the run, and anything that confused you.
```

By hand:

    cargo install --locked --git https://github.com/heimann/vibecheck-cli vibecheck
    vibecheck adopt
    git add -A && git commit -m "Add vibecheck"
    vibecheck --nothing-to-show "adds vibecheck"

A green check on GitHub for each commit vibecheck passed, without running
the tests again: [the GitHub check](github.md).

Later, if people outside the repo need to trust it: a team server that
countersigns each record (`vibecheck login`, `vibecheck submit`). More in
[every command](cli.md).

To bring a teammate into your team on the team server, the team's owner (whoever
made it with `vibecheck login --create-team`) runs

    vibecheck team add <their GitHub login>

and the teammate signs in with `vibecheck login --server <url> --team <team>`.
Only the owner can add people; anyone else is refused.
