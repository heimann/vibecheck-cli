import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import fc from 'fast-check';
import { check, chainStart, label, propertySeed, regressionId } from '../index.mjs';

// The same known values the Rust crate's digest tests check, computed with
// sha256sum, so every runner derives seeds and chains identically.
test('seeds and chains match the Rust harness', () => {
  assert.equal(propertySeed(42, 'sorts'), 0x4d9a9f16);
  assert.equal(chainStart(), '273f9ea66803a9298974789a5281531ce0aa478052032e7c507eba7290aa4d15');
});

function withEnv(env, fn) {
  const saved = { ...process.env };
  Object.assign(process.env, env);
  return fn().finally(() => {
    for (const k of Object.keys(env)) delete process.env[k];
    Object.assign(process.env, saved);
  });
}

const readReport = (path) =>
  readFileSync(path, 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));

test('a passing property reports its cases, labels and checkpoints', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'vcsim-'));
  const report = join(dir, 'r.jsonl');
  await withEnv({ VIBECHECK_SIM_REPORT: report, VIBECHECK_SIM_SEED: '7', VIBECHECK_SIM_CASES: '200' }, () =>
    check('reverse-twice', fc.array(fc.integer()), (xs) => {
      label(xs.length === 0 ? 'empty' : 'nonempty');
      assert.deepEqual([...xs].reverse().reverse(), xs);
    }),
  );
  const [start, end] = readReport(report);
  assert.equal(start.seed, String(propertySeed(7, 'reverse-twice')));
  assert.equal(end.passed, 200);
  assert.equal(end.labels.empty + end.labels.nonempty, 200);
  assert.deepEqual(Object.keys(end.checkpoints).sort(), ['1', '10', '100']);
});

test('a failure shrinks, is reported, and replays from the kept entry', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'vcsim-'));
  const report = join(dir, 'r.jsonl');
  const env = { VIBECHECK_SIM_REPORT: report, VIBECHECK_SIM_SEED: '3', VIBECHECK_SIM_CASES: '1000' };
  const buggy = (n) => n < 300;
  await assert.rejects(withEnv(env, () => check('small', fc.nat(1000), buggy)), /shrunk/);
  const failure = readReport(report).find((l) => l.t === 'failure');
  assert.equal(failure.input, '300', 'shrunk to the boundary');
  const entry = {
    property: 'small',
    id: regressionId('small', failure.replay),
    replay: failure.replay,
    input: failure.input,
    message: failure.message,
    seed: failure.seed,
  };
  const regs = join(dir, 'k.sim-regressions.jsonl');
  writeFileSync(regs, JSON.stringify(entry) + '\n');
  const report2 = join(dir, 'r2.jsonl');
  const env2 = { ...env, VIBECHECK_SIM_REPORT: report2, VIBECHECK_SIM_CASES: '10', VIBECHECK_SIM_REGRESSIONS: regs };
  await assert.rejects(withEnv(env2, () => check('small', fc.nat(1000), buggy)), /kept failure/);
  assert.equal(readReport(report2).find((l) => l.t === 'regression').outcome, 'fail');
  const report3 = join(dir, 'r3.jsonl');
  await withEnv({ ...env2, VIBECHECK_SIM_REPORT: report3 }, () => check('small', fc.nat(1000), () => true));
  assert.equal(readReport(report3).find((l) => l.t === 'regression').outcome, 'pass');
});
