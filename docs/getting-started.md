# Getting started

Paste this into your coding agent, in your project:

```text copy Copy Prompt
Put vibecheck on this project.

vibecheck runs the project's checks (tests, lint and so on) on a clean copy of each commit and commits a signed record of what passed beside the code, so anyone can check it instead of taking "tests pass" on trust. It also keeps claims: plain sentences about what the code does, each with a test. No account is needed to start; a team server is optional, for later.

1. Unless `vibecheck --version` works, install it (needs Rust 1.100 or newer):
   cargo install --locked --git https://github.com/heimann/vibecheck-cli vibecheck

2. In the repo root, with everything committed, run `vibecheck adopt`. It copies the checks from CI into vibecheck.toml and writes claims.toml and a section of AGENTS.md. It never replaces a file the repo already has. If there is no CI, put the project's real test and lint commands in vibecheck.toml yourself. If CI tests several versions and adopt warns about it, rerun with `--matrix <key>=<value>`.

3. Read vibecheck.toml. Each check runs in a fresh copy with no installed dependencies, so installs (`npm ci`, `mix deps.get`, `uv sync`) go in a [[setup]] step. If a check needs a tool this machine lacks, install it so later shells have it too. Never drop or weaken a check to get a pass; if one truly can't run here (secrets, a cloud service, a deploy), take it out and tell me why.

4. Commit, then run:
   vibecheck --nothing-to-show "adds vibecheck"
   If it says there is nothing to compare with yet, add `--base HEAD~1`. If it fails, `vibecheck explain HEAD` says why. Fix, commit, and run it again until it passes or you need me. If a check failed for a reason outside the code, run it again unchanged and tell me.

5. From now on, run `vibecheck` before every push and push its record commit too. A change that makes the code do something new adds a claim (AGENTS.md says how); a change with nothing to show passes `--nothing-to-show "<why>"`.

6. Don't push, change CI, or sign in anywhere. When done, tell me in a few plain sentences: which checks run, what you left out and why, what you installed, and how the run went.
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

`vibecheck login` signs you in to vibecheck.help in a browser. The first
time, it makes you a team named after your GitHub login, which you own.
To use your own team server instead, add `--server <url>`.

To bring a teammate into your team, the team's owner runs

    vibecheck team add <their GitHub login>

and the teammate signs in with `vibecheck login`.
Only the owner can add people; anyone else is refused.

While a team server is invite only (vibecheck.help is, for now), only the
people who run it and the people they invite can sign in and start a team.
Whoever runs it invites someone with

    vibecheck invite <their GitHub login>

and that person then signs in with GitHub on the web app or with
`vibecheck login`. A teammate an owner added with `vibecheck team add` can
sign in to that team without an invite, but can't start a team of their own.
