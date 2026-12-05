---
name: using-vibecheck
description: "Works with vibecheck claims and evidence: which claims cover a file, specifying a new claim with a test that shows the change, checking a change before pushing, and digging into why something is not proven. Use in any repo with a vibecheck.toml or claims.toml, before editing covered files, and before pushing or saying a change is done."
---

# Using vibecheck

vibecheck keeps **claims**: plain sentences in `claims.toml` about what the system does, each with a test. It runs the checks and claim tests on the committed change in a clean copy, and signs the result. A claim is **shown** only when its test fails on the old code with an assertion and passes on the new code. Nothing counts unless this machine re-checks the evidence.

Use the `vibecheck_*` MCP tools when they are available. Otherwise run the CLI command next to each step. Every command takes `--json`.

## Workflow

1. **Before editing**, ask which claims cover the files you will touch:
   `vibecheck_claims_for_file {paths}` or `vibecheck covers <path>... --json`.
   Keep those claims true. If your task requires changing what one says, stop and tell a person. Do not reword, narrow, or delete a claim to make a run pass.
2. **For a behavior change**, specify a claim for what the change makes true:
   `vibecheck_specify_claim`, or add a `[[claim]]` to `claims.toml` by hand.
   - `says`: one sentence a person can check, such as "Each collection name on an inbox row links to that collection."
   - The test must fail on today's code by printing `fails_with`, such as `AssertionError`. A test that crashes, or fails on a missing import, does not count. Run it on the old code yourself first.
   - Leave `depends_on` out unless you are sure. Narrowing it is your say-so, and is always reported as not proven.
   - Name the test files in `test.files`, since vibecheck copies only those into the old code.
3. **Commit everything**: code, `claims.toml`, and tests. In git, uncommitted edits are refused. In jj, the working copy is recorded automatically.
4. **Check before pushing**: `vibecheck_check` or `vibecheck --json`.
   - Done means `ready: true` (state `proven_here`) and, when the repo has claims, `latest.claims.evidence` is `shown`.
   - A refactor with nothing to show: pass `nothing_to_show` (CLI: `--nothing-to-show "pure refactor, same behavior"`). It passes, but the run says the change is not shown. Keep the reason honest.
5. **If not ready, dig in**, then fix, commit, and check again:
   - `vibecheck_explain {ref}` or `vibecheck explain HEAD --json`: one reason per line, with the tail of each failing log.
   - `vibecheck_explain {claim}` or `vibecheck explain HEAD --claim <id> --json`: why one claim isn't shown (passed on the old code, failed without `fails_with`, failed on the new code, no test, `already_true`).
   - `vibecheck_logs {check}` or `vibecheck logs HEAD <check>`: one check's full log.

## Reviewing someone else's change

When you are asked to review a change, run `vibecheck review --session <your own session id> --guide <file.json>` (there is no MCP tool for it). Never review a change you wrote: the guide must come from a session other than the author's, and the CLI refuses it otherwise.

Before running it, read the diff (`git diff <base> HEAD`) and `claims.toml`, then write the guide: a short guided reading for someone who has never seen this code, as a sharp analyst would give it. Write it outside `.vibecheck/`, such as in `/tmp/guide.json`:

```json
{
  "summary": "Why this change matters, in two or three plain sentences.",
  "stops": [
    {
      "path": "src/price.py",
      "start_line": 4,
      "end_line": 5,
      "title": "Large orders get 10 off",
      "why": "What these lines do and what would go wrong without them.",
      "claims": ["discount"]
    }
  ]
}
```

- `summary`: at most 400 characters. Say why the change matters, not what each line does.
- `stops`: 1 to 8, usually 3 to 5, in reading order. Each covers lines the change touched, numbered from 1 in the new version of that file.
- `title`: at most 80 characters. `why`: at most 600, saying what this part does and why.
- `claims`: the ids of the claims whose tests cover these lines. Leave it empty when no claim does, and say in `why` what is not proven yet. Never name a claim just because it is nearby.

The review stops before running anything when a stop names a file the change did not touch, lines past the file's end, or a claim `claims.toml` does not define. The guide is your words, not proof: it never changes an outcome, and each record lists it under not proven.

## States

| State | Meaning | Exit |
| --- | --- | --- |
| `proven_here` | The latest run passed, and this machine re-checked its signature, logs, and tree | 0 |
| `failed` | The latest run on this exact code failed | 1 |
| `not_run` | No run on this exact code. Earlier versions of a jj change never count | 5 |
| `recorded_not_checked` | Only a short record exists, and nothing behind it was checked | 6 |
| `cant_tell` | Evidence exists but fails its own checks. Never treat it as passing | 7 |

Usage errors exit 2, uncommitted changes exit 3, and internal errors exit 4.

## Rules

- Never write or edit anything under `.vibecheck/`.
- Never edit `vibecheck.toml` to make a check pass. If a check is wrong, say so and stop.
- Report the `not_proven` lines with any result you pass on. They are part of the answer.
- Session ids, authors, and signing keys nobody has vouched for are self-reported. Never present them as proof of who ran something.
- For an audit, `vibecheck_history {branch, since}` or `vibecheck history main --since YYYY-MM-DD --json` lists every change that landed and marks the gaps.
