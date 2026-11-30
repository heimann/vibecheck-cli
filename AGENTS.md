# vibecheck-cli

`docs/spec.md` describes current behavior at the top, then the v0 spec verbatim. Its "For whoever implements this"
section and five ordered principles govern every change; a false pass is the
worst outcome.

## Layout

- `crates/vibecheck-result`: the pass/fail decision, proved with Verus. Keep it
  tiny and inside the Verus subset.
- `crates/vibecheck-core`: the pure core. No OS calls: every effect goes
  through the four traits in `src/traits.rs` (Clock, FileSystem, Git,
  ProcessRunner). `crates/vibecheck-core/clippy.toml` denies the std APIs that
  bypass them; extend that list when you find a gap. `src/sim/` is the
  test-only deterministic simulator: keep failing seeds in its
  `REGRESSIONS`, and run more with `VIBECHECK_SIM_SEEDS=50000`.
- `simulation/`: `vibecheck-sim`, property and simulation evidence (seeds,
  faults, shrinking, kept failures) for Rust, fast-check and StreamData; see
  its README. Its library is pure except `host.rs`; the purity test covers
  it. Never delete a line from a `*.sim-regressions.jsonl` file.
- `crates/vibecheck`: the thin shell. `src/os.rs` implements the traits for
  the real machine; `src/main.rs` parses arguments. `tests/core_purity.rs`
  fails on OS access or an unreviewed dependency in the core.

- `compliance/`: `vibecheck-audit`, which exports evidence as an offline-
  checkable audit pack, and the control map in `controls.toml`. A control may
  never say more than the pack's own facts allow; `verify.py` recomputes them.
  Its test needs `python3`.
- `adopt/`: `vibecheck adopt` (`adopt/README.md`), from a repo's GitHub
  Actions to vibecheck. Pure like the core: effects go through the core's
  traits and its own `traits::Host`, implemented in
  `crates/vibecheck/src/adopt_host.rs`; `tests/core_purity.rs` scans it.
  It never calls a CI job safe to switch off without a failure both caught.
- `gate/`: the continuous shipping gate (`gate/README.md`). `gate/decide` is
  proved with Verus (claim `gate-decision-is-proved`); `gate/core` is pure, enforced by
  `gate/cli/tests/purity.rs`.

- `github/vibecheck.yml`: the GitHub check template (`docs/github.md`). It
  pins a vibecheck version; the `github-pin` check fails when the record
  format moved past it, and says which commit to pin.

## Toolchain

- Rust 1.100.0 (pinned in `rust-toolchain.toml`) with clippy and rustfmt.
- Verus 0.2026.11.22.1ce6a59: unzip
  `https://github.com/verus-lang/verus/releases/download/release/0.2026.11.22.1ce6a59/verus-0.2026.11.22.1ce6a59-x86-linux.zip`
  and put its directory on `PATH` (it provides `cargo-verus`). The `vstd`
  pins in `Cargo.toml` must match this release.

## Checks (the same ones `vibecheck.toml` runs)

```sh
cargo fmt --all -- --check
./scripts/workspace-tests.sh   # cargo test --workspace, minus files claims run whole
cargo clippy --workspace --all-targets --locked -- -D warnings
./scripts/verus-verify.sh
```

## TigerStyle rules in force

Assertions stay on in release builds; every input has a bound in
`crates/vibecheck-core/src/limits.rs`; no `unwrap`/`expect` outside tests
(clippy denies them); no recursion; files are written atomically.

## Before merge

1. Commit all changes. Do not leave uncommitted work.
2. If the change makes vibecheck do something new or different, add a claim
   to `claims.toml` whose test, in its own file listed in `files`, fails on
   the old code with the `fails_with` text and passes on the new. If there is
   truly nothing to show, pass `--nothing-to-show "<why>"` instead.
   Never delete or weaken a claim to get a pass.

   Retiring or replacing a claim or an evidence record needs no person's
   approval while nothing is live (dmeh's rule). Decide it yourself, under
   these conditions:
   - A replacement claim is at least as strict and covers every old case.
     It names what it replaces and why (a comment in `claims.toml`), and
     its test fails on the old code.
   - Retire a record only with `vibecheck evidence retire <dir> --reason
     "<why>"`; never delete one by hand. A retired record never counts
     toward a verdict, and retiring one that says broken never clears the
     broken state: only fresh evidence does.
   - Each one is still flagged for people: verify flags a removed or
     redefined claim, and `vibecheck claims` and `gate` flag a retired record.
   - Loosening a promise still needs its reason written in the change.
   Run `git fetch` then `vibecheck verify --base origin/main` (or your remote's main).
3. If it exits non-zero, read the logs it points to, fix the failures, commit, and run it again.
4. Do not edit `vibecheck.toml` to make a check pass. If a check is wrong, say so in the PR and stop.
5. Paste the output of `vibecheck show --markdown` into the PR description.
6. Never write or edit files under `.vibecheck/` by hand.

## Pushing to main

Many threads push to main, and a full verify takes minutes, so push with
`scripts/land.sh` rather than by hand. It is a merge queue: it takes a ticket
(branch `landing-queue/...`), and every landing in line verifies at the same
time on its own machine, rebased onto the landing directly ahead of it (or
onto main), dropping old `vibecheck: pass for` proof commits. Each landing is
verified against the exact commit before it, so its claims keep their own
outcome. The landing at the front pushes once it passed on the latest main,
together with the passed landings right behind it: their commits, then their
proofs. When something ahead changes (a landing failed or left, or main
moved), the ones behind verify again; a landing whose verify failed on top of
one that then failed is not blamed. The push takes a lock (branch
`landing-lock`) for a few seconds and is never forced; a push GitHub refuses
while main has not moved is retried, with GitHub's reply printed. A ticket is
re-signed every minute and skipped after 5 minutes without; it gives up when
the queue ahead has not moved for 45 minutes. Older copies of land.sh in line
are waited for.

```sh
scripts/land.sh --remote origin --build                 # change with a new claim
scripts/land.sh --remote origin --build -- --nothing-to-show "<why>"
```

Claims added at the end of `claims.toml` by two threads no longer conflict: land.sh merges that file claim by claim (`scripts/claims-merge.py`, named in `.gitattributes`) and refuses only when both sides changed or removed the same claim.

Exit 0 pushed, 1 verify failed (log in `/tmp/vibecheck-land.log`), 2 your
commits conflict with main, or the rebase dropped or changed a claim you did
not change (`scripts/claims-guard.py` compares every claim; rebase by hand,
then run it again), 3 no ticket, no lock, or the queue stopped moving. Never push to main without it, and never delete `landing-lock` unless
you hold it.
