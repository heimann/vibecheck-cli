Vibecheck spec
Current behavior, Nov 28, 2026. The v0 spec follows below it, unchanged, and its five principles still govern every change. dmeh decided on Nov 28 that the v0 sequencing and "not in v0" limits no longer bind; the shared shapes every part builds against are in the claims and evidence contract (https://ampcode.com/artifacts/vibecheck-claims-and-evidence-contract-e7e21eb1-a02c-4594-94ab-82d5a395509a).
Claims
A claim is one plain sentence about what the system does, kept in claims.toml at the repo root and committed with the code. It names what it depends on (paths and globs, default the whole tree), other claims it needs, the weakest evidence strength that counts, and optionally a test:
version = 0

[[claim]]
id = "collection-names-link"
says = "Each collection name on an inbox row links to that collection."
depends_on = ["assets/js/inbox/Row.tsx"]
required_strength = "shown"

[claim.test]
run = "node --test assets/js/inbox/test/row.test.tsx"
files = ["assets/js/inbox/test/row.test.tsx"]
fails_with = "AssertionError"
What verify does with claims
1.  Reads claims.toml at the base and at the new code from git, so nothing in a worktree can change them.
2.  Runs the checks on the new code, as v0 did, then every claim test there. A check may list when_changed paths (as depends_on takes them): it then runs only when a file the change touched matches one, and every check runs when vibecheck.toml changed. A skipped check counts for nothing: the bundle lists it under skipped with its paths, validate rejects a skip the changed paths do not justify, at least one required check always runs, and the run names the skipped checks under not proven. The 7200 s limit counts setup and the checks that run; the ones every run takes must fit it on their own. When the change edited a kept claim's test (its command, its files list, or a file on it), the base's version of that test also runs on the new code, then the new files are put back; the claim holds only if both pass, so weakening a test cannot hide a break.
3.  For each claim new in this change (and not marked already_true), makes a second clean worktree of the base, copies in only that claim's test files (keeping the executable bit git records), runs setup, and runs the test. A copied file the base already tracks, such as a shared test helper, is put back afterwards, and the base copy counts as unchanged only if the copy was still as written. It counts as failed before only if the base copy was set up, its tracked files stayed unchanged, and the test exited non-zero by itself, in time, with fails_with in its log. A crash or a pass on the old code proves nothing.
4.  Decides the outcome with compute_outcome in crates/vibecheck-result, proved with Verus:
• fail: any check fails, any claim test fails on the new code, or a new claim was not shown.
• pass, change shown: at least one new claim, every one shown.
• pass, change not shown: no new claim, and the agent passed --nothing-to-show "<why>" (self-reported).
• fail: claims.toml exists, no new claim, no reason.
• pass, not set up: no claims.toml at the base or the new code (v0 behavior).
5.  A kept claim whose dependencies the change touched (its own test files left out) reads "holds for old cases only", names the touched files, and is listed under not proven: its test passing shows only the cases it already had, not that new code there keeps it. This flags, it does not block. When the change also edits that claim's test, the new test runs on the base copy too (the bundle's kept record carries it as rerun, log logs/claims/before/<id>.log). If it fails there the way a new claim's test must, and both the new and old tests pass now, the claim is shown for this change: it is not old_cases_only, it counts as a shown claim for the run's result, and its evidence record says shown against the same base. When the change edits a kept claim's test but touches none of its code, the base has the same code, so the new test runs instead on the base of the claim's last shown record at the run's base (one that passes the shared checker): the code from before the behavior. It is recorded as the rerun's origin (commit, its own setup, and whether its files stayed unchanged; logs logs/origin/<commit>/setup/ and logs/claims/origin/<id>.log), and the evidence record names that commit as its base. A rerun that shows nothing is only reported; it never fails the run. A claim on the default whole tree is touched by every change. The default stays (narrowing it silently could leave out a file the claim really depends on), but verify warns on stderr, naming each such claim a change touched, so its author can list the paths. Its state is old_cases_only everywhere it is exported, and it is never counted as proof about the change: while one is present, the headline drops "nothing else broke" and names it, and the commit lookup says it is not proven for the change.
6.  Flags removed claims and every change to a kept claim's sentence, test, failure text, dependencies or required strength, for a person to look at. Claims with no test are flagged too when a change adds or redefines them, and recorded in the bundle's untested list. Flags never block.
7.  Records each claim's claim_sha256 (its whole definition) and deps_sha256 (the files it depends on) in the bundle, schema vibecheck/attestation/v1, and sets VIBECHECK_BASE_COMMIT for every step. v0 bundles still validate. Also records, under environment.tools_ran, the version of each common toolchain (elixir, erlang, node, python3, go, rustc) the checks were seen running, from /proc while they run (setup steps don't count): Erlang and Elixir read from the files of the install the running VM names, the others asked of the exact executable that ran. A tool no check was seen running (too short-lived, in its own process group, or on a system without /proc), seen in more than one version, or whose version can't be read, is left out. Bundles without it read as before; bundles from vibecheck 47e550f2 until tools_ran came in wrote environment.tools instead, from vibecheck's own PATH up to 74f3282a, and since a bundle can't say which, environment.tools still reads but is never given out as the run's versions. It also fingerprints global settings files outside the repo (~/.gitconfig, $XDG_CONFIG_HOME/git/config, ~/.npmrc, yarn, cargo, pip, gem and hg configs, shell startup files, ~/.ssh/config, ~/.netrc) by hash before the first step and after the last; when any changed, verify warns, records their names (never their contents) under environment.global_settings_changed, and show lists it as not proven. It never changes the verdict. Every step gets GIT_CONFIG_GLOBAL pointing at the run's own copy of the machine's global git config (the XDG one, then ~/.gitconfig), kept beside the run's worktree and removed afterwards, so a check's git config --global never changes the machine; a config that passes or sets GIT_CONFIG_GLOBAL keeps its own. vibecheck.toml's [env] set table (such as set = { CI = "true" }) gives every step fixed values, named in env_passed; a name both passed and set, or VIBECHECK_BASE_COMMIT, is a config error. 
8.  Commits one signed evidence record (vibecheck/evidence/v1) for each new or kept claim whose test it ran, under .vibecheck/evidence/<id>/<record sha256>/, with its logs beside it: holds and shown when the test failed on the old code and passes now, holds when it only passes now, broken when it fails now. Records are only ever added, or retired with vibecheck evidence retire. Each lists what it does not prove: that the test checks the sentence, that the logs were not forged on the signing machine, that the run was hermetic, and, when depends_on is narrowed, that it lists everything. The checker that reads them (signature, log hashes, recomputed outcome and strength) is vibecheck_core::evidence, shared with the gate and the audit pack. For a proof record it re-reads the stored Verus log and counts the record as proved only when Verus ran strictly and proved every named function, and the statement proved is the one the claim pins; otherwise it is inconclusive, with the reasons. A body that says more than its log, or whose not proven lines leave out anything it assumed or left unchecked, is rejected. Failing to write a record warns and does not change the outcome.
vibecheck evidence add <record.json|dir> keeps a record another tool made (a reviewer, a simulation, a runtime probe) the same way: it runs the shared checker on the record and the logs beside it, refuses it unless claims.toml at HEAD defines its claim with the same claim_sha256 and the repo has its commit with its tree, then stores it under .vibecheck/evidence/<id>/<record sha256>/ (with receipt.json, if any) and commits only that directory. It says whether the record's deps_sha256 matches HEAD; a record that does not match is kept but does not count for HEAD. Storing a record decides nothing: every reader checks it again against its own pinned keys. evidence add, claims and gate take --claims <file>, a .toml path from the repo root (default claims.toml), to read the claims from another file at the commit, such as examples/health/claims.toml; paths inside it stay relative to the repo root, its records go under the same .vibecheck/evidence/<id>/, and the report names the file in claims_file.
vibecheck claims [<commit>] [--base <ref>] [--json] prints every claim's state at a commit (schema vibecheck/claims/v1) from the records committed under .vibecheck/evidence, using the gate's claim graph (states from the proved functions in gate/decide). vibecheck gate takes the same arguments plus --require self-signed|countersigned|re-run and --ledger-key <file> (keys are never read from the repo), and exits 0 only when a passing run bundle covers the exact code and every claim holds. The base defaults to the one the run bundle names. A kept claim the change touched (its test files left out) whose only counted evidence is its own test passing reads old_cases_only and is not ready; other valid evidence at the same deps_sha256 that meets its required strength, such as a review, clears it. Any record that fails its own checks keeps the commit from being ready, since it might be one that says broken. With no claims.toml, nothing is ready. On a machine signed in to a team server (vibecheck login, which saves the team server's public key to the config dir's ledger_keys file, refusing a key that did not sign the login's session), claims and gate read that file when no --ledger-key is given, and gate with no --require requires re-run and says so; signed out, gate requires self-signed with only the keys named.
Fresh evidence about the change clears old_cases_only: a test record for the claim, shown (it failed on the old code and passes now) against the same base the run bundle used, or a holding review record at the same deps_sha256 whose killed mutants include a file the bundle lists as touched. With the review, the claim's passing test counts as shown, and the claim lists as not proven that the review's breaks cover every line the change added. Evidence shown against other code, or a review of files the change did not touch, does not clear it. vibecheck evidence add of a record already committed at HEAD says so and exits 0.
vibecheck evidence retire <record dir> --reason "<why>" is the one supported way to take a record out of .vibecheck/evidence/: it refuses unless the directory is a record committed at HEAD whose files in the worktree are exactly as committed, then moves it to .vibecheck/retired/<id>/<sha>/ with the reason in retired.txt and commits only that move. It says what the record said, by the shared checker: holds or anything else no longer counts; broken, said loudly, still counts as broken, so retiring never clears a broken claim (only a change to the code it depends on does); a record that cannot be checked, said loudly, might have said broken and is no longer read. vibecheck claims and gate flag every record retired since the base, the same way they flag a removed claim, and flags never change readiness. A record that cannot be checked but says (unchecked) it was made for another wording of a claim defined here, or other versions of the files it depends on, could not count for this code even if it checked out, so it reads out of date and is flagged instead of keeping the commit from being ready; one about this wording at these dependencies, or about a claim not defined here, still blocks. The shipping gate refuses a change that deletes a live or retired record, allows a retirement only with a reason, and holds it for the owner's retire-record approval when its policy holds removals.
A review record judges each deliberate break by one rule, vibecheck_core::verdict, which the reviewer uses to label it and every reader uses to recompute it: caught when the claim's test exited 0 without the break (in time, no failure summary or build error in its log) and exits 1 to 127 by itself with it (in time, no build error, no tracked file other than the broken one changed); a pass is a survivor, a build error did not build, anything else is unclear. The record states how each run ended and the clean run, and a label its logs do not give is refused, not corrected. A caught break whose log has no test runner's failure summary adds "which assertion caught a break where only the test's exit code shows it failed; its log does not say" under not proven. A review record that does not state its runs (written before they were) never holds and clears nothing: a survivor still makes it broken, but no killed label is believed. A review earns reviewed only from two verified sessions that differ: the reviewer's, from the record's own session block, and the author's, from the author's run bundle for the reviewed commit, which the review carries as one of its logs (body author_bundle). Both statements must be signed by a ledger key the reader pinned. Session names the reviewer writes itself (author_session, reviewer_session) never count. Otherwise the record stays valid but reads inconclusive for that reader, and it clears nothing. The bundle matches the review by its tree hash, and by its base when the review names one, since the review's own commit is the proof commit verify added after the code. A carried bundle that is not authentic or not for the reviewed code makes the record invalid. Each break in a review body's mutants names its line: line, a whole number, the 1-based line it broke in the reviewed commit's version of its path, so a diff can mark which claims caught a break on each added line and which breaks went unnoticed. A line below 1 or past 4194304 (limits.rs MAX_MUTANT_LINE) makes the record invalid, as a malformed patch hash does; records written before lines were kept have none and read as before. A reader built before line was added refuses a record that has it as an unknown field. A review body may carry a guide, the reviewing agent's walk through the change (vibecheck review --guide <file.json>): summary, why the change matters, at most 400 characters; and 1 to 8 stops, each with path, start_line and end_line (1-based, start_line <= end_line <= 4194304), title (at most 80 characters), why (at most 600) and claims, the ids of the claims that cover those lines, empty when nothing does. Characters are Unicode scalar values. The guide is the reviewer's words, not evidence: no outcome or strength reads it, and a record that carries one lists "that the guide reads the change rightly: it is the reviewer's own words, and no outcome counts it" under not proven. A guide out of those bounds, or without that line, makes the record invalid. The reviewer also refuses, before signing, a stop in a file the change did not touch or past that file's end, a claim id claims.toml does not define, and a guide from a review run in the author's own session; a record alone cannot show those, so readers do not recheck them. Records without a guide read as before; a reader built before guide was added refuses a record that has one.
A test's files may be empty only when already_true, since nothing is copied onto the old code. An already_true claim with test files may name fails_with; it is used only when a later change touches its code and edits its test, which then runs on the old code like any edited kept test. A claim may also carry [claim.runtime] (probes, min_observations, environment, default production), [claim.review] (mutate), [claim.compare] (declared) and [claim.proof] (crate, functions, statement_sha256, assumes). Each is bounded, counts in claim_sha256 only when present, and any change to it is flagged; a change to a proof's pinned statement is called out, since only a person who read the statement may set it. A proof claim's depends_on must cover its whole crate.
Not proven, and always said so: that a claim's test checks what its sentence says; that a narrowed depends_on lists everything the claim depends on; that a reason for having nothing to show is true.
Simulation
The simulator also generates claims (none, new, kept and new, removed, already true), runs the base copy with faults, and checks the outcome against what the simulated processes really did. It must reach shown, not shown, not set up, and failing claims. A rule that ignored fails_with was caught as a false pass and is kept as regression seed 847. Some seeds edit a kept claim's test; a rule that ignored its old test was caught as a false pass and is kept as seed 1772.

Vibecheck v0 spec: vibecheck verify
Nov 27, 2026 · @David Heimann
Why this exists
Vibecheck exists to answer one question about a change: is there evidence, which someone else can check, that it does what it is supposed to do?
The problem
Agents now write most of the code, and write it faster than it can be reviewed. Teams respond by piling more into CI: test suites, review bots, scanners. Two things go wrong.
• CI becomes the bottleneck. Every change waits for a fresh machine to boot and redo work the agent has already done on a machine that was already warm.
• CI becomes theater. A green check says some commands exited 0. It does not say what was verified, how, or whether that was the right thing to verify for this change.
As models improve, the structure of the code matters less to the people responsible for it. What matters is behavior: is it doing what we think it is doing, and did anything change that we did not intend?
The idea
Replace the merge-time gate with continuous verification. The agent that makes a change also produces evidence for it, where the work happens: what it ran, against exactly which code, with what result. That evidence is signed, tied to the session that produced it, and cheap for anyone else to check.
The merge decision then rests on the evidence, not on a rerun. So does an audit. A control such as SOC 2 change management asks for proof that risk was managed on every change, and a complete evidence trail is better proof than a human clicking approve.
What v0 is for
v0 is the smallest piece that can show whether this works: one command that captures honest evidence for one change. Everything else in the idea (independent review, behavioral diffs, a ledger for auditors) is built on that piece, so it has to be trustworthy first.
For whoever implements this
The sections below are a first design, not a contract. They will have gaps and mistakes. When the spec is silent, or a detail works against the purpose above, stop and say so; do not implement the detail anyway. Reason from these principles, in this order:
1.  A false pass is the worst outcome. A tool that says a change is verified when it is not is worse than no tool. When in doubt, fail, refuse, or record the doubt in the bundle.
2.  Record what happened, not a summary of it. Exit codes, hashes and logs are evidence. A field that says "tests passed" with nothing behind it is a claim.
3.  Someone else must be able to check it. If a part of the bundle cannot be verified by a second party on a second machine, it is not doing its job.
4.  Say what is not proven. The bundle should make its own limits visible: shared caches, self-reported fields, a dirty tree.
5.  It has to be fast enough to run on every change. If people or agents skip it because it is slow, nothing above matters.
If you find a better design for any section that serves these principles, propose it before building.
Summary
v0 is one Rust CLI command, vibecheck verify, that re-runs a repo's checks in a clean worktree and writes a signed evidence bundle for the change.
It tests one hypothesis: a merge decision can be made from the bundle alone, without waiting on CI.
v0 is done when every agent-written change in the trial repos has gone through it for two weeks, alongside existing CI, and the two trial numbers are recorded (see Trial plan).
Scope
v0 covers evidence capture only: what ran, against which tree, with what result.
Goals
• One command an agent runs before merge, on the machine it is already working on.
• Checks run in a clean checkout of the committed change, not the agent's working directory.
• A machine-readable bundle: tree hash, base commit, each command, exit code, log hash, timings.
• A local signature over the bundle.
• A local run log, so the trial numbers come from data and not from memory.
Non-goals for v0
• Web product, accounts, API tokens, or server-side storage.
• An independent reviewing agent.
• Behavioral diff or declared intent.
• Risk scoring or policy tiers.
• Selecting only the affected tests. v0 runs whatever the config lists.
• VM or container snapshot forks. A git worktree stands in for now.
• Replacing CI. CI stays on as ground truth during the trial.
CLI interface
Four commands; verify is the only one agents call.
Command
What it does
vibecheck init
Writes a starter vibecheck.toml and generates an ed25519 signing key in the user's config directory.
vibecheck verify
Runs the configured checks against the head commit in a clean worktree, then writes and signs the bundle.
vibecheck show <bundle>
Prints a human-readable summary. --markdown gives a block to paste into a PR description.
vibecheck validate <bundle>
Checks the schema, the signature, and that the bundle's tree hash matches a given commit. Safe to run on a different machine.
Flags for verify
Flag
Default
Meaning
--base <ref>
main
Branch the change will merge into. The bundle records the merge-base.
--head <ref>
HEAD
Commit to verify.
--out <dir>
.vibecheck/out/<head-sha>/
Where the bundle and logs go. This directory must be gitignored.
--session <id>
$VIBECHECK_SESSION
Agent session id, recorded as self-reported.
--keep-worktree
off
Leave the worktree in place for debugging.
--allow-dirty
off
Run with uncommitted changes. The bundle is marked dirty and validate rejects it.
Exit codes for verify
Code
Meaning
0
Every required check passed. Bundle written.
1
At least one required check failed or timed out. Bundle still written.
2
Config or usage error. No bundle.
3
Uncommitted changes and no --allow-dirty. No bundle.
The bundle is never written inside the tree it attests, because that would change the tree hash.
Verification flow
verify checks out the committed change into a fresh worktree, runs every check there, and records what happened.
1.  Resolve the head commit and the merge-base with --base. Refuse to run if the working tree has uncommitted changes.
2.  Create a detached worktree of head in a temp directory (git worktree add --detach). Untracked and ignored files from the agent's checkout do not come along.
3.  Link in the cache directories named in the config, and record which ones were shared.
4.  Run the setup commands in the worktree.
5.  Run each check in order with a scrubbed environment: only the variables the config allows are passed through. Capture combined stdout and stderr to a log file, plus exit code and duration. Enforce the timeout.
6.  Keep going after a failed check, so the bundle is complete.
7.  Record the change itself: paths changed between merge-base and head, the diff stat, and whether vibecheck.toml changed.
8.  Assemble the bundle, sign it, and write it with the logs to the output directory.
9.  Append one line to .vibecheck/runs.jsonl: head commit, result, duration, timestamp.
10.  Remove the worktree and exit with the code above.
Checks run sequentially in v0. Parallel checks are a later optimization.
Config file
One vibecheck.toml at the repo root lists the checks; the example below is for a Rust repo.
version = 0

[env]
pass = ["PATH", "HOME", "CARGO_HOME"]  # everything else is scrubbed
cache_dirs = ["target"]                 # linked in from the main checkout

[[setup]]
run = "cargo fetch --locked"

[[check]]
id = "tests"
kind = "test"
run = "cargo test --locked"
required = true
timeout_secs = 900

[[check]]
id = "lint"
kind = "static-analysis"
run = "cargo clippy --all-targets -- -D warnings"
required = true

[[check]]
id = "audit"
kind = "security"
run = "cargo audit"
required = false
• kind is a label for the bundle and for later policy. v0 does not act on it.
• required = false checks are run and recorded, but do not affect the exit code.
• The config lives in the tree, so an agent can weaken it. The bundle records the config's hash and flags any change to it between merge-base and head.
Attestation bundle
The bundle is one JSON file, attestation.json, with the check logs beside it in logs/.
{
  "schema": "vibecheck/attestation/v0",
  "subject": {
    "repo": "<remote url>",
    "head_commit": "<sha>",
    "tree_hash": "<sha>",
    "base_commit": "<merge-base sha>"
  },
  "change": {
    "files_changed": 7,
    "insertions": 142,
    "deletions": 38,
    "paths": ["src/verify.rs", "src/bundle.rs"],
    "config_changed": false
  },
  "environment": {
    "clean_worktree": true,
    "dirty": false,
    "platform": "linux-x86_64",
    "vibecheck_version": "0.1.0",
    "env_passed": ["PATH", "HOME", "CARGO_HOME"],
    "caches_shared": ["target"],
    "config_sha256": "<hex>"
  },
  "agent": {
    "session": "<self-reported id>"
  },
  "checks": [
    {
      "id": "tests",
      "kind": "test",
      "command": "cargo test --locked",
      "required": true,
      "exit_code": 0,
      "timed_out": false,
      "duration_ms": 48211,
      "log_path": "logs/tests.log",
      "log_sha256": "<hex>"
    }
  ],
  "result": "pass",
  "started_at": "<RFC 3339>",
  "finished_at": "<RFC 3339>",
  "signature": {
    "alg": "ed25519",
    "key_id": "<sha256 of public key>",
    "sig": "<base64>"
  }
}
• tree_hash is the anchor. Two commits with the same tree share a valid bundle; any change to the code invalidates it.
• result is pass only if every required check exited 0 without timing out.
• The signature covers the canonical JSON of every field except signature.
• Logs are stored whole and referenced by hash, so the bundle stays small and the evidence can still be audited.
• The shape maps cleanly onto an in-toto statement later (subject plus predicate). v0 keeps its own schema to stay simple.
Signing and trust model
v0 protects against accident and confusion, not against an adversary: the signing key sits on the same machine as the agent.
What a valid bundle shows
• These commands ran against exactly this tree, in a checkout with no uncommitted or untracked files.
• They returned these exit codes and produced these logs.
• The bundle has not been edited since vibecheck wrote it.
What it does not show
• That the tests are meaningful. A test that asserts nothing still passes.
• That the agent did not forge it. Anything with access to the key can sign.
• That the environment was hermetic. Shared caches, the global toolchain and the network can all differ from CI.
Mitigations in v0
• A change to vibecheck.toml is flagged in the bundle for a human to look at.
• validate can be run on a second machine against the pushed commit.
• The scrubbed environment and the recorded cache list make environment drift visible.
The real fix is for the runtime or a server to countersign, so the agent never holds the key. That is listed under Later.
AGENTS.md integration
Add this block to each trial repo's AGENTS.md.
## Before merge

1. Commit all changes. Do not leave uncommitted work.
2. Run `vibecheck verify --base main`.
3. If it exits non-zero, read the logs it points to, fix the failures, commit, and run it again.
4. Do not edit `vibecheck.toml` to make a check pass. If a check is wrong, say so in the PR and stop.
5. Paste the output of `vibecheck show --markdown` into the PR description.
6. Never write or edit files under `.vibecheck/` by hand.
Engineering standards
The CLI is the thing that vouches for other code, so it is built to a higher bar than the code it checks: TigerStyle throughout, deterministic simulation testing for everything that touches the outside world, and Verus proofs for the small core that decides pass or fail.
Language: Rust. Verus only verifies Rust, so wanting it settles the choice over Zig.
Architecture: a pure core and a thin shell
• The core takes data in and returns data out: config parsing, result computation, canonical serialization, signing input, bundle validation. No I/O, no clock, no randomness.
• The shell does every effect through four traits: Clock, FileSystem, Git, ProcessRunner. Production and the simulator each implement them.
• Nothing outside the shell may call the OS directly. Enforce it with a lint, not by convention.
TigerStyle rules
• Assert preconditions, postconditions and invariants, in release builds too. A violated assertion aborts with no bundle written.
• Put an explicit upper bound on everything: number of checks, command length, log size, changed paths recorded, timeout, total run time. Exceeding a bound is an error, never a truncation that goes unrecorded.
• Handle every error explicitly. No unwrap or expect outside tests, and no ignored results.
• No recursion, no unbounded loops, and functions short enough to read on one screen.
• Keep dependencies few and audited. Each one is listed in the spec with the reason it is there.
• Write files atomically: write to a temp file, fsync, then rename. A bundle either exists whole or not at all.
Deterministic simulation testing
A simulator implements the four traits from a single seed and injects faults. Every failure reproduces from its seed.
• Faults to inject: a check that hangs, is killed, or exits with a signal; a disk that fills mid-log; a partial write; a failed rename; a worktree that cannot be created or removed; a clock that jumps; an interrupt at any step.
• Run a large number of seeds on every change to the CLI, and keep failing seeds as regression tests.
Invariants the simulator checks after every run:
1.  A bundle says pass only if every required check exited 0 without timing out.
2.  Every log hash in a signed bundle matches the log on disk.
3.  A crash at any step leaves no file that validate accepts.
4.  The exit code agrees with the bundle's result.
5.  The worktree is removed, or its path is reported.
6.  The user's own checkout and index are never modified.
Verus scope
Prove the parts where a bug would make a false attestation, and nothing else at first.
• Result computation: invariant 1 above, as a proved postcondition.
• Canonical serialization: the same bundle always produces the same bytes, and parsing those bytes returns the same bundle.
• Validation: validate accepts a bundle only if the signature covers exactly the bytes it parsed.
The signature primitive itself comes from an audited crate and is trusted, not proved.
Sequencing
• For the trial: the core and shell split, the TigerStyle rules, the simulator with invariants 1 to 6, and the Verus proof of result computation. That proof is a few lines over a list of check results and does not depend on the bundle schema. Writing it first also keeps the core inside the subset of Rust that Verus accepts.
• After the trial: the Verus proofs of canonical serialization and validation. Both are tied to the bundle's shape, which will change once real use starts.
Trial plan
Run verify on every agent-written change in the trial repos for two weeks, with CI left on as ground truth, and decide from three numbers.
Number
How to get it
What it tells you
Misses
Changes where the bundle said pass and CI then failed.
Whether the bundle can stand in for CI.
Catches
First verify run on a change the agent considered finished, where a required check failed. Read from runs.jsonl.
Whether the clean worktree finds things the agent's own run did not.
Speed
Median verify duration against median CI wall time for the same changes.
Whether this removes the bottleneck.
Reading the result
• Zero misses, or every miss explained by a check that CI runs and the config does not: the bundle is a usable merge signal. Move to the reviewer agent.
• Misses caused by environment differences: hermeticity is the next problem, ahead of everything under Later.
• No catches across the trial: the clean worktree adds little over the agent's own run, and the value has to come from the audit trail and speed alone.
• verify not clearly faster than CI: look at cache sharing before going further.
For each miss and each catch, write one line on the cause. Those notes decide what gets built next.
Later
None of this is in v0; the order below is a first guess that the trial should revise.
1.  Independent reviewer agent. A second agent in a separate session reviews the change. Its findings and how each was resolved go into the bundle.
2.  Declared intent and behavioral diff. The authoring agent states what behavior should change. Old and new run against the same inputs, and any undeclared difference is a finding.
3.  Countersigning and the web ledger. The CLI posts the bundle with an API token. The server countersigns, stores it, and exports it as evidence for audits such as SOC 2.
4.  Snapshot forks. Replace the worktree with a fork of a clean environment snapshot, for real hermeticity.
5.  Risk tiers and policy. Human-owned rules map a change's risk to the evidence it needs. The authoring agent cannot edit them.
6.  Claim freshness. Re-verify only what a change could have broken, and skip unaffected checks.
Open questions
• Where should bundles live so they are visible at merge time: the PR description, git notes, or only the server?
• Should checks run with the network off by default?
• Should a bundle expire if the base branch has moved since it was written?