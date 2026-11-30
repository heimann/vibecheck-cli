#!/usr/bin/env node
// A stand-in for the claims part of `vibecheck verify`, until the core ships
// it: for each claim in examples/ui-app/claims.toml, run its test on HEAD in
// a clean worktree, and for each new or redefined claim, also on the base
// with the claim's test files copied in. Then say which strength each claim
// earned, using the rules in the claims and evidence contract.
//
//   node examples/ui-app/scripts/claims.mjs [--base origin/main]
//
// Under vibecheck verify, the base is the run's own ($VIBECHECK_BASE_COMMIT),
// whatever --base says, so both compare against the same commit.
//
// A kept claim (unchanged since the base) is judged as verify judges it:
// its test must pass on the new code, and its strength comes from the
// evidence records committed for it, which this script does not read, so it
// says "kept" rather than holds. When the change touched what a kept claim
// depends on, it reads "old cases only": its test passing shows only that
// the old cases still pass.
//
// Exits 0 unless a claim's test fails on the new code, or a new or
// redefined claim does not reach its required strength. Logs go to
// $TMPDIR/vibecheck-claims/<head>/, never into the repo.
import { execFileSync, spawnSync } from "node:child_process"
import { cpSync, existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs"
import { tmpdir } from "node:os"
import { dirname, join, matchesGlob } from "node:path"
import { parse } from "smol-toml"

const claimsPath = "examples/ui-app/claims.toml"
const appDir = "examples/ui-app"
const baseArg = process.argv.includes("--base")
  ? process.argv[process.argv.indexOf("--base") + 1]
  : "origin/main"

const git = (...args) =>
  execFileSync("git", args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }).trim()
const root = git("rev-parse", "--show-toplevel")
process.chdir(root)
// vibecheck leaves .vibecheck/ out of the tree it checks, so ignore it too.
const dirty = git("status", "--porcelain", "--", ".", ":(exclude).vibecheck")
if (dirty !== "") {
  console.error(`uncommitted changes: commit first, so the run matches a commit\n${dirty}`)
  process.exit(3)
}
const head = git("rev-parse", "HEAD")
const base = process.env.VIBECHECK_BASE_COMMIT || git("merge-base", baseArg, head)
const touched = git("diff", "--name-only", base, head).split("\n").filter((p) => p !== "")

const claimsAt = (commit) => {
  try {
    return parse(git("show", `${commit}:${claimsPath}`)).claim ?? []
  } catch {
    return []
  }
}
const withDefaults = (claim) => ({
  depends_on: ["**"],
  needs: [],
  required_strength: "checked",
  ...claim,
  test: claim.test === undefined
    ? undefined
    : { already_true: false, timeout_secs: 300, kind: "test", ...claim.test }
})
const canonical = (value) =>
  Array.isArray(value)
    ? `[${value.map(canonical).join(",")}]`
    : value !== null && typeof value === "object"
    ? `{${Object.keys(value).filter((k) => value[k] !== undefined).sort()
      .map((k) => `${JSON.stringify(k)}:${canonical(value[k])}`).join(",")}}`
    : JSON.stringify(value)

const headClaims = claimsAt(head).map(withDefaults)
const baseClaims = new Map(claimsAt(base).map(withDefaults).map((c) => [c.id, canonical(c)]))

const logDir = join(tmpdir(), "vibecheck-claims", head.slice(0, 12))
mkdirSync(logDir, { recursive: true })

// A fresh detached worktree with the app's dependencies installed from the
// lockfile, offline, so nothing from this checkout's node_modules comes along.
const worktree = (commit) => {
  const dir = mkdtempSync(join(tmpdir(), "vc-claim-"))
  rmSync(dir, { recursive: true })
  git("worktree", "add", "--detach", "--quiet", dir, commit)
  return dir
}
const install = (dir) => {
  if (!existsSync(join(dir, appDir, "pnpm-lock.yaml"))) return
  spawnSync("pnpm", ["install", "--frozen-lockfile", "--offline", "--silent"], {
    cwd: join(dir, appDir),
    stdio: "ignore"
  })
}
const run = (dir, test, name) => {
  const started = Date.now()
  const result = spawnSync("sh", ["-c", test.run], {
    cwd: dir,
    encoding: "utf8",
    timeout: test.timeout_secs * 1000,
    env: { PATH: process.env.PATH, HOME: process.env.HOME, CI: "1", NO_COLOR: "1" }
  })
  const log = `${result.stdout ?? ""}${result.stderr ?? ""}`
  writeFileSync(join(logDir, `${name}.log`), log)
  return {
    exit_code: result.status,
    timed_out: result.error?.code === "ETIMEDOUT",
    duration_ms: Date.now() - started,
    log
  }
}

const after = worktree(head)
install(after)
let before
const results = []
for (const claim of headClaims) {
  const isNew = baseClaims.get(claim.id) !== canonical(claim)
  const row = { id: claim.id, isNew, required: claim.required_strength, labels: [], notes: [] }
  if (!isNew) {
    const own = new Set(claim.test?.files ?? [])
    const hit = touched.filter((p) => !own.has(p) && (claim.depends_on ?? []).some((g) => matchesGlob(p, g)))
    if (hit.length > 0) {
      row.oldCasesOnly = true
      row.notes.push(`this change touched ${hit.slice(0, 5).join(", ")}${hit.length > 5 ? ", ..." : ""}: its test passing shows only the old cases`)
    }
  }
  results.push(row)
  if (claim.test === undefined) {
    row.notes.push("no test: needs outside evidence")
    continue
  }
  const a = run(after, claim.test, `${claim.id}.after`)
  if (a.exit_code !== 0 || a.timed_out) {
    row.broken = true
    row.notes.push(`fails on the new code (exit ${a.exit_code}${a.timed_out ? ", timed out" : ""})`)
    continue
  }
  row.labels.push("checked")
  if (claim.test.kind === "simulation") {
    const counts = [...a.log.matchAll(/^vibecheck-inputs: (\d+)$/gm)].map((m) => Number(m[1]))
    const inputs = counts.length === 0 ? 0 : Math.min(...counts)
    row.notes.push(`${inputs} generated cases (self-reported by the test)`)
    if (inputs >= 100) row.labels.push("shown_broadly")
  }
  if (isNew && !claim.test.already_true) {
    if (before === undefined) {
      before = worktree(base)
      install(before)
    }
    for (const file of claim.test.files) {
      mkdirSync(dirname(join(before, file)), { recursive: true })
      cpSync(join(after, file), join(before, file))
    }
    const b = run(before, claim.test, `${claim.id}.before`)
    const matched = b.log.split("\n").find((line) => line.includes(claim.test.fails_with))
    if (b.exit_code !== 0 && !b.timed_out && matched !== undefined) {
      row.labels.push("shown")
      row.notes.push(`old code failed: ${matched.trim().slice(0, 100)}`)
    } else {
      row.notes.push(
        b.exit_code === 0
          ? "old code passed too, so this run shows nothing changed"
          : `old code failed, but not with "${claim.test.fails_with}"`
      )
    }
    // Put the old code back, so one claim's copied files can't help another.
    git("-C", before, "reset", "--hard", "--quiet")
    git("-C", before, "clean", "-fdq", "-e", "node_modules")
  }
}

const order = ["checked", "shown", "shown_broadly"]
const earned = (row) =>
  row.labels.some((label) =>
    label === row.required ||
    (order.includes(row.required) && order.indexOf(label) >= order.indexOf(row.required))
  )
// A kept claim's strength is in its committed records, not in this run.
const meets = (row) => !row.broken && (row.isNew ? earned(row) : row.labels.includes("checked"))
const stateOf = (row) =>
  row.broken ? "broken"
  : !row.isNew ? (row.labels.includes("checked") ? (row.oldCasesOnly ? "old-only" : "kept") : "unproven")
  : earned(row) ? "holds"
  : row.labels.length > 0 ? "weak"
  : "unproven"

console.log(`claims at ${head.slice(0, 12)}, base ${base.slice(0, 12)}`)
for (const row of results) {
  const state = stateOf(row)
  console.log(
    `  ${state.padEnd(8)} ${row.id}${row.isNew ? " (new)" : ""}: ` +
      `${row.labels.join(", ") || "nothing"} (needs ${row.required})`
  )
  for (const note of row.notes) console.log(`           ${note}`)
}
console.log(`logs: ${logDir}`)
for (const dir of [after, before]) {
  if (dir !== undefined) git("worktree", "remove", "--force", dir)
}
process.exit(results.every(meets) ? 0 : 1)
