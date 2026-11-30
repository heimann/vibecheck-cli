// End to end: a real MCP session against the real vibecheck binary in a
// scratch repo. Run with VIBECHECK_BIN pointing at a built binary:
//   VIBECHECK_BIN=target/debug/vibecheck node --test agent/mcp/
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawn, execFileSync } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";

const BIN = resolve(process.env.VIBECHECK_BIN || "target/debug/vibecheck");
const SERVER = new URL("./server.mjs", import.meta.url).pathname;

function scratch() {
  const root = mkdtempSync(join(tmpdir(), "vibecheck-mcp-"));
  const repo = join(root, "repo");
  const env = {
    PATH: process.env.PATH,
    HOME: join(root, "home"),
    GIT_AUTHOR_NAME: "t", GIT_AUTHOR_EMAIL: "t@t", GIT_COMMITTER_NAME: "t", GIT_COMMITTER_EMAIL: "t@t",
  };
  execFileSync("mkdir", ["-p", repo, env.HOME]);
  const git = (...a) => execFileSync("git", a, { cwd: repo, env });
  git("init", "-q", "-b", "main", ".");
  writeFileSync(join(repo, ".gitignore"), ".vibecheck/\n");
  writeFileSync(join(repo, "row.html"), "<span>Reading</span>\n");
  writeFileSync(join(repo, "vibecheck.toml"),
    'version = 0\n[env]\npass = ["PATH"]\n[[check]]\nid = "ok"\nkind = "test"\nrun = "true"\nrequired = true\n');
  writeFileSync(join(repo, "claims.toml"), "version = 0\n");
  git("add", "-A");
  git("commit", "-qm", "init");
  git("checkout", "-qb", "feature");
  return { root, repo, env, git };
}

function client(repo, env) {
  const p = spawn(process.execPath, [SERVER], { env: { ...env, VIBECHECK_BIN: BIN, VIBECHECK_REPO: repo }, stdio: ["pipe", "pipe", "inherit"] });
  const pending = new Map();
  createInterface({ input: p.stdout }).on("line", (l) => {
    const m = JSON.parse(l);
    pending.get(m.id)?.(m);
  });
  let n = 0;
  const call = (method, params) => new Promise((ok) => {
    const id = ++n;
    pending.set(id, ok);
    p.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
  });
  const tool = async (name, args = {}) => (await call("tools/call", { name, arguments: args })).result;
  return { call, tool, close: () => p.kill() };
}

test("an agent specifies a claim, checks it, and digs into it", async () => {
  const s = scratch();
  const c = client(s.repo, s.env);
  try {
    const init = await c.call("initialize", { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "t", version: "0" } });
    assert.equal(init.result.serverInfo.name, "vibecheck");
    const names = (await c.call("tools/list", {})).result.tools.map((t) => t.name);
    for (const n of ["vibecheck_status", "vibecheck_claims_for_file", "vibecheck_specify_claim", "vibecheck_check", "vibecheck_explain", "vibecheck_logs", "vibecheck_history"])
      assert.ok(names.includes(n), n);

    let r = await c.tool("vibecheck_claims_for_file", { paths: ["row.html"] });
    assert.equal(r.isError, false);
    assert.deepEqual(r.structuredContent.answer.files[0].claims, []);

    // A claim whose test fails on the old code as an assertion.
    r = await c.tool("vibecheck_specify_claim", {
      claim: {
        id: "names-link",
        says: "Each collection name links to its collection.",
        depends_on: ["row.html"],
        test: { run: "sh tests/link.sh", files: ["tests/link.sh"], fails_with: "AssertionError" },
      },
      test_files: { "tests/link.sh": 'grep -q href row.html || { echo "AssertionError: no link"; exit 1; }\n' },
    });
    assert.equal(r.isError, false, JSON.stringify(r));
    r = await c.tool("vibecheck_specify_claim", { claim: { id: "names-link", says: "again" } });
    assert.equal(r.isError, true, "a second claim with the same id is refused");
    r = await c.tool("vibecheck_specify_claim", { claim: { id: "x", says: "y" }, test_files: { "../evil": "" } });
    assert.equal(r.isError, true, "writes outside the repo are refused");

    r = await c.tool("vibecheck_claims_for_file", { paths: ["row.html", "README"] });
    assert.equal(r.structuredContent.answer.files[0].claims[0].id, "names-link");
    assert.equal(r.structuredContent.answer.files[1].claims.length, 0);

    // Not committed yet: refused, never a pass.
    r = await c.tool("vibecheck_check");
    assert.equal(r.isError, true);
    assert.equal(r.structuredContent.exit_code, 3);

    writeFileSync(join(s.repo, "row.html"), '<a href="/c/1">Reading</a>\n');
    s.git("add", "-A");
    s.git("commit", "-qm", "names link");
    r = await c.tool("vibecheck_check");
    assert.equal(r.isError, false, JSON.stringify(r));
    assert.equal(r.structuredContent.ready, true);
    assert.equal(r.structuredContent.answer.state, "proven_here");
    assert.equal(r.structuredContent.answer.latest.claims.evidence, "shown");

    r = await c.tool("vibecheck_explain", { claim: "names-link" });
    assert.equal(r.structuredContent.answer.latest_run_says, "shown");
    assert.ok(r.structuredContent.answer.not_proven.some((l) => l.includes("depends_on")));

    r = await c.tool("vibecheck_status", { ref: "feature" });
    assert.equal(r.structuredContent.answer.resolved_as, "branch");
    assert.equal(r.structuredContent.ready, true);
  } finally {
    c.close();
    rmSync(s.root, { recursive: true, force: true });
  }
});

test("a claim test that passes on the old code is explained, not counted", async () => {
  const s = scratch();
  const c = client(s.repo, s.env);
  try {
    await c.tool("vibecheck_specify_claim", {
      claim: { id: "always", says: "Rows render.", test: { run: "true", files: ["row.html"], fails_with: "AssertionError" } },
    });
    s.git("add", "-A");
    s.git("commit", "-qm", "claim that shows nothing");
    let r = await c.tool("vibecheck_check");
    assert.equal(r.structuredContent.ready, false);
    assert.equal(r.structuredContent.answer.state, "failed");
    r = await c.tool("vibecheck_explain", { claim: "always" });
    assert.equal(r.structuredContent.answer.latest_run_says, "not shown");
    assert.equal(r.structuredContent.answer.reasons[0].kind, "not_shown_on_old_code");
  } finally {
    c.close();
    rmSync(s.root, { recursive: true, force: true });
  }
});
