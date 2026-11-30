#!/usr/bin/env node
// vibecheck MCP server: lets an agent ask which claims cover a file, specify
// a new claim, check a change before pushing, and dig into why something is
// not proven. Every answer is the vibecheck CLI's own `--json`, passed
// through unchanged, so this server can never say more than the CLI proves.
//
// Speaks MCP over stdio (newline-delimited JSON-RPC 2.0). No dependencies.
// Env: VIBECHECK_BIN (default `vibecheck` on PATH), VIBECHECK_REPO (default
// the server's working directory), VIBECHECK_SESSION (recorded, self-reported).

import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, isAbsolute, join, normalize, relative, resolve } from "node:path";
import { createInterface } from "node:readline";

const BIN = process.env.VIBECHECK_BIN || "vibecheck";
const PROTOCOL = "2025-06-18";
const VERSION = "0.1.0";
const MAX_OUTPUT = 32 * 1024 * 1024;

/** Runs the CLI; resolves with exit code, stdout, stderr. Never rejects. */
export function vibecheck(args, cwd) {
  return new Promise((done) => {
    let out = "";
    let err = "";
    let child;
    try {
      child = spawn(BIN, args, { cwd, stdio: ["ignore", "pipe", "pipe"] });
    } catch (e) {
      done({ code: 127, stdout: "", stderr: String(e) });
      return;
    }
    child.stdout.on("data", (d) => {
      if (out.length < MAX_OUTPUT) out += d;
    });
    child.stderr.on("data", (d) => {
      if (err.length < MAX_OUTPUT) err += d;
    });
    child.on("error", (e) => done({ code: 127, stdout: out, stderr: `cannot run ${BIN}: ${e.message}` }));
    child.on("close", (code) => done({ code: code ?? 128, stdout: out, stderr: err }));
  });
}

function repoOf(args) {
  return resolve(args.repo || process.env.VIBECHECK_REPO || process.cwd());
}

/** The CLI's exit codes that mean it answered (a state), not that it broke. */
const ANSWERS = { 0: "proven_here", 1: "failed", 5: "not_run", 6: "recorded_not_checked", 7: "cant_tell" };

/** The code you are on: `@` in a jj repo (git's HEAD is jj's parent there). */
const here = (a) => (existsSync(join(repoOf(a), ".jj")) ? "@" : "HEAD");

function result(obj, isError = false) {
  return {
    content: [{ type: "text", text: JSON.stringify(obj) }],
    structuredContent: obj,
    isError,
  };
}

function failure(message, extra = {}) {
  return result({ error: message, ...extra }, true);
}

/** Runs a `--json` CLI command and passes its answer through unchanged. */
async function jsonCall(args, repo, what) {
  const r = await vibecheck(args, repo);
  if (!(r.code in ANSWERS) || !r.stdout.trim().startsWith("{")) {
    return failure(`vibecheck ${what} stopped (exit ${r.code})`, {
      exit_code: r.code,
      stderr: r.stderr.trim().split("\n").slice(-20).join("\n"),
    });
  }
  let answer;
  try {
    answer = JSON.parse(r.stdout);
  } catch {
    return failure(`vibecheck ${what} printed something that is not JSON`, { stdout: r.stdout.slice(0, 2000) });
  }
  return result({ exit_code: r.code, ready: r.code === 0, answer });
}

const ID = /^[a-z0-9][a-z0-9_-]{0,63}$/;

/** A TOML basic string. JSON's escapes are all valid TOML escapes. */
const tomlString = (s) => JSON.stringify(String(s));
const tomlArray = (xs) => `[${xs.map(tomlString).join(", ")}]`;

/** One `[[claim]]` table in the shape claims.toml (contract 1) takes. */
export function claimToml(c) {
  const lines = ["", "[[claim]]", `id = ${tomlString(c.id)}`, `says = ${tomlString(c.says)}`];
  if (c.depends_on) lines.push(`depends_on = ${tomlArray(c.depends_on)}`);
  if (c.needs && c.needs.length) lines.push(`needs = ${tomlArray(c.needs)}`);
  if (c.required_strength) lines.push(`required_strength = ${tomlString(c.required_strength)}`);
  if (c.test) {
    const t = c.test;
    lines.push("", "[claim.test]", `run = ${tomlString(t.run)}`, `files = ${tomlArray(t.files || [])}`);
    if (t.fails_with !== undefined) lines.push(`fails_with = ${tomlString(t.fails_with)}`);
    if (t.already_true) lines.push("already_true = true");
    if (t.timeout_secs) lines.push(`timeout_secs = ${Math.floor(t.timeout_secs)}`);
    if (t.kind) lines.push(`kind = ${tomlString(t.kind)}`);
  }
  return lines.join("\n") + "\n";
}

/** A path inside the repo that is not vibecheck's own, or an error. */
function safePath(repo, p) {
  if (typeof p !== "string" || !p || isAbsolute(p)) return { error: `${JSON.stringify(p)} must be a path relative to the repo` };
  const rel = normalize(p);
  const abs = resolve(repo, rel);
  if (relative(repo, abs).startsWith("..") || rel.split("/").includes("..")) return { error: `${p} is outside the repo` };
  if (rel === ".vibecheck" || rel.startsWith(".vibecheck/")) return { error: "never write under .vibecheck/" };
  return { rel, abs };
}

function checkClaim(c) {
  if (!c || typeof c !== "object") return "claim is required";
  if (!ID.test(c.id || "")) return "id: lowercase letters, digits, - and _, starting with a letter or digit, at most 64 bytes";
  if (!c.says || typeof c.says !== "string") return "says: one plain sentence about what the system does";
  if (c.test) {
    if (!c.test.run) return "test.run is required";
    if (!Array.isArray(c.test.files) || c.test.files.length === 0) return "test.files: the test files to copy into the old code";
    if (!c.test.already_true && !c.test.fails_with)
      return "test.fails_with is required unless already_true: text the old-code log must contain, such as AssertionError";
  }
  return null;
}

async function specifyClaim(args) {
  const repo = repoOf(args);
  const c = args.claim;
  const bad = checkClaim(c);
  if (bad) return failure(bad);
  const file = join(repo, "claims.toml");
  const before = existsSync(file) ? readFileSync(file, "utf8") : null;
  if (before !== null && new RegExp(`^\\s*id\\s*=\\s*"${c.id}"\\s*$`, "m").test(before))
    return failure(`claim ${c.id} already exists in claims.toml; rewording a claim makes its evidence stale and is flagged, so give a new id`);
  const written = [];
  const testFiles = args.test_files || {};
  for (const [p, content] of Object.entries(testFiles)) {
    const s = safePath(repo, p);
    if (s.error) return failure(s.error);
    if (existsSync(s.abs) && !args.overwrite) return failure(`${s.rel} exists; pass overwrite: true to replace it`);
  }
  for (const [p, content] of Object.entries(testFiles)) {
    const s = safePath(repo, p);
    mkdirSync(dirname(s.abs), { recursive: true });
    writeFileSync(s.abs, String(content));
    written.push(s.rel);
  }
  const block = claimToml(c);
  writeFileSync(file, (before ?? "version = 0\n") + block);
  // The CLI's own parser decides whether the file is valid; undo if not.
  const r = await vibecheck(["covers", "claims.toml", "--json"], repo);
  if (r.code !== 0) {
    if (before === null) writeFileSync(file, "");
    else writeFileSync(file, before);
    return failure("vibecheck rejected the claim; claims.toml was put back", { stderr: r.stderr.trim() });
  }
  return result({
    written: ["claims.toml", ...written],
    claim_toml: block.trim(),
    next: [
      "Make the change so the claim becomes true, if it is not yet.",
      "Commit everything (claims.toml, the test, the code).",
      "Call vibecheck_check. The claim is shown only if its test fails on the old code with fails_with in the log, and passes on the new code.",
    ],
    not_proven: ["that the test checks what the sentence says: say so honestly in the sentence, and keep the test narrow"],
  });
}

const S = (description, extra = {}) => ({ type: "string", description, ...extra });
const REPO = S("Repo directory. Default: VIBECHECK_REPO or the server's working directory.");
const REF = S("A commit, jj change id, branch, or `@`. Default: the code you are on (HEAD; in a jj repo, @).");

export const TOOLS = [
  {
    name: "vibecheck_status",
    title: "What is known about this code",
    description:
      "Looks up the latest run for a commit, jj change or branch, re-checks its evidence on this machine, and returns one state: proven_here, failed, recorded_not_checked, not_run, or cant_tell. Only proven_here means ready. Never runs checks. Branches report their tip; `answer.branch` says how far the base moved.",
    inputSchema: { type: "object", properties: { ref: REF, base: S("Base branch for a branch view. Default main."), offline: { type: "boolean" }, repo: REPO } },
    run: (a) => jsonCall([a.ref || here(a), "--json", ...(a.base ? ["--base", a.base] : []), ...(a.offline ? ["--offline"] : [])], repoOf(a), "lookup"),
  },
  {
    name: "vibecheck_claims_for_file",
    title: "Which claims cover these files",
    description:
      "Before editing files, ask which claims (plain sentences in claims.toml about what the system does) depend on them or test them. Change those files only in ways that keep the claims true; if a claim must change, say so to a person. Reads claims.toml on disk unless `at` names a commit. Does not say whether a claim holds.",
    inputSchema: {
      type: "object",
      required: ["paths"],
      properties: { paths: { type: "array", items: { type: "string" }, minItems: 1 }, at: S("Read claims.toml at this commit instead of on disk."), repo: REPO },
    },
    run: (a) => jsonCall(["covers", ...a.paths, "--json", ...(a.at ? ["--at", a.at] : [])], repoOf(a), "covers"),
  },
  {
    name: "vibecheck_specify_claim",
    title: "Specify a new claim with its test",
    description:
      "Adds one claim to claims.toml: a plain sentence about what your change makes true, and the test that shows it. The test must FAIL on the old code with `fails_with` in its output (an assertion, not a crash) and PASS on the new code; vibecheck runs it both ways. Optionally writes the test files. Never edits an existing claim. Commit afterwards, then call vibecheck_check.",
    inputSchema: {
      type: "object",
      required: ["claim"],
      properties: {
        claim: {
          type: "object",
          required: ["id", "says"],
          properties: {
            id: S("lowercase-with-dashes, unique"),
            says: S("One plain sentence about behavior, such as: Each collection name on an inbox row links to that collection."),
            depends_on: { type: "array", items: { type: "string" }, description: "Paths and globs the claim depends on. Omit for the whole tree (safest: narrowing is your say-so and is always reported as unproven)." },
            needs: { type: "array", items: { type: "string" } },
            required_strength: {
              type: "string",
              enum: ["checked", "shown", "shown_broadly", "reviewed", "proved", "observed"],
              description: "Weakest evidence that counts. Default checked (its test passes on the code). shown: it failed on the old code and passes on the new. Others need review, proof, or runtime evidence.",
            },
            test: {
              type: "object",
              required: ["run", "files"],
              properties: {
                run: S("Command that runs only this claim's test, from the repo root."),
                files: { type: "array", items: { type: "string" }, description: "Test files, copied into the old code to run it there." },
                fails_with: S("Text the old-code log must contain, such as AssertionError."),
                already_true: { type: "boolean", description: "Behavior the code already had; never run on old code, so never shown." },
                timeout_secs: { type: "integer" },
                kind: { type: "string", enum: ["test", "simulation", "proof"] },
              },
            },
          },
        },
        test_files: { type: "object", additionalProperties: { type: "string" }, description: "Files to write, path -> content, relative to the repo." },
        overwrite: { type: "boolean" },
        repo: REPO,
      },
    },
    run: specifyClaim,
  },
  {
    name: "vibecheck_check",
    title: "Check this change before pushing",
    description:
      "Runs the repo's checks and claim tests on the committed change in a clean copy (skipped if this exact code is already proven), then returns the same answer as vibecheck_status. Commit first; in git, uncommitted edits are refused. Takes minutes. If the change adds no claim, pass nothing_to_show with one honest reason (such as `pure refactor, same behavior`); it passes but says the change is not shown.",
    inputSchema: {
      type: "object",
      properties: {
        nothing_to_show: S("Why this change has nothing to show (self-reported, recorded)."),
        rerun: { type: "boolean", description: "Run again even if already proven." },
        base: S("Branch the change lands on. Default main; when main is this very change (repos that commit straight to main), vibecheck uses origin/main. A run whose base is the change itself compares nothing and is reported as a warning."),
        session: S("Your session id, recorded as self-reported. Default VIBECHECK_SESSION."),
        repo: REPO,
      },
    },
    run: (a) =>
      jsonCall(
        [
          "--json",
          ...(a.rerun ? ["--rerun"] : []),
          ...(a.base ? ["--base", a.base] : []),
          ...(a.nothing_to_show ? ["--nothing-to-show", a.nothing_to_show] : []),
          ...(a.session || process.env.VIBECHECK_SESSION ? ["--session", a.session || process.env.VIBECHECK_SESSION] : []),
        ],
        repoOf(a),
        "check",
      ),
  },
  {
    name: "vibecheck_explain",
    title: "Why is this not proven",
    description:
      "One reason per line why a commit is not proven, with the last lines of each failing log. With `claim`, digs into one claim instead: its definition, its old-code and new-code runs, and why it is not shown (passed on old code, crashed instead of asserting, failed on new code, no test, already_true).",
    inputSchema: { type: "object", properties: { ref: REF, claim: S("A claim id to dig into."), repo: REPO } },
    run: (a) => jsonCall(["explain", a.ref || here(a), "--json", ...(a.claim ? ["--claim", a.claim] : [])], repoOf(a), "explain"),
  },
  {
    name: "vibecheck_logs",
    title: "One check's full log",
    description: "The full log (or its last `tail` lines) of one check from the latest checked run of this code. Only logs whose hashes check out are shown.",
    inputSchema: { type: "object", required: ["check"], properties: { ref: REF, check: S("A check id (tests), or a log name: setup/1, claims/before/<claim id>, claims/after/<claim id>, base/setup/1. vibecheck_status lists them in answer.latest.logs."), tail: { type: "integer", minimum: 1 }, repo: REPO } },
    run: async (a) => {
      const r = await vibecheck(["logs", a.ref || here(a), a.check, ...(a.tail ? ["--tail", String(a.tail)] : [])], repoOf(a));
      if (r.code !== 0) return failure(r.stderr.trim() || `exit ${r.code}`, { exit_code: r.code });
      return { content: [{ type: "text", text: r.stdout }], structuredContent: { check: a.check, log: r.stdout } };
    },
  },
  {
    name: "vibecheck_history",
    title: "Audit what landed",
    description: "Every change that landed on a branch, newest first, with its state; gaps (landed with no evidence) are marked. ready is true only if every one is proven_here.",
    inputSchema: { type: "object", properties: { branch: S("Default main."), since: S("YYYY-MM-DD"), limit: { type: "integer", minimum: 1, maximum: 2000 }, repo: REPO } },
    run: (a) =>
      jsonCall(
        ["history", a.branch || "main", "--json", ...(a.since ? ["--since", a.since] : []), ...(a.limit ? ["--limit", String(a.limit)] : [])],
        repoOf(a),
        "history",
      ),
  },
];

async function handle(msg) {
  const { id, method, params } = msg;
  switch (method) {
    case "initialize":
      return {
        protocolVersion: params?.protocolVersion || PROTOCOL,
        capabilities: { tools: { listChanged: false } },
        serverInfo: { name: "vibecheck", version: VERSION },
        instructions:
          "vibecheck keeps plain-sentence claims about what the code does, and signed evidence for them. Before editing, call vibecheck_claims_for_file. For a behavior change, call vibecheck_specify_claim with a test that fails on the old code and passes on the new. Commit, then call vibecheck_check. Only `ready: true` (state proven_here) means proven. If not, call vibecheck_explain. Never write under .vibecheck/, never weaken vibecheck.toml or a claim to pass.",
      };
    case "ping":
      return {};
    case "tools/list":
      return { tools: TOOLS.map(({ run, ...t }) => t) };
    case "tools/call": {
      const tool = TOOLS.find((t) => t.name === params?.name);
      if (!tool) throw { code: -32602, message: `unknown tool ${params?.name}` };
      return tool.run(params.arguments || {});
    }
    default:
      if (id === undefined) return undefined;
      throw { code: -32601, message: `method not found: ${method}` };
  }
}

export function serve(input = process.stdin, output = process.stdout) {
  const send = (m) => output.write(JSON.stringify(m) + "\n");
  const rl = createInterface({ input });
  rl.on("line", async (line) => {
    if (!line.trim()) return;
    let msg;
    try {
      msg = JSON.parse(line);
    } catch {
      send({ jsonrpc: "2.0", id: null, error: { code: -32700, message: "parse error" } });
      return;
    }
    try {
      const res = await handle(msg);
      if (msg.id !== undefined && res !== undefined) send({ jsonrpc: "2.0", id: msg.id, result: res });
    } catch (e) {
      if (msg.id !== undefined) send({ jsonrpc: "2.0", id: msg.id, error: { code: e.code || -32603, message: e.message || String(e) } });
    }
  });
  return rl;
}

if (import.meta.url === `file://${process.argv[1]}` || process.argv[1]?.endsWith("server.mjs")) serve();
