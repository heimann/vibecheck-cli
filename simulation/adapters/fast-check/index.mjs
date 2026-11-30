// vibecheck-sim adapter for fast-check. A property checked with `check`
// runs with the seed and case count `vibecheck-sim run` passes, replays the
// kept failures, and appends the `vibecheck/sim-report/v1` lines that the
// driver judges. Outside the driver it runs as an ordinary test (seed 0, 100
// cases). See simulation/README.md.

import { createHash } from 'node:crypto';
import { appendFileSync, readFileSync } from 'node:fs';
import fc from 'fast-check';

export const RUNNER = 'vibecheck-sim-fast-check';

const sha256 = (s) => createHash('sha256').update(s, 'utf8').digest('hex');

/** The same derivation as the Rust crate: first 8 hex digits of sha256("<base>:<name>"). */
export function propertySeed(base, name) {
  return parseInt(sha256(`${base}:${name}`).slice(0, 8), 16);
}

export const chainStart = () => sha256('vibecheck-sim/v1');
const chainNext = (prev, rendered) => sha256(`${prev}\n${rendered}`);

function isCheckpoint(n) {
  let k = 1;
  while (k < n) k *= 10;
  return k === n;
}

/** The first 16 hex digits of sha256(property + "\n" + canonical replay), as in Rust. */
export function regressionId(property, replay) {
  return sha256(`${property}\n${canonical(replay)}`).slice(0, 16);
}

function canonical(v) {
  if (Array.isArray(v)) return `[${v.map(canonical).join(',')}]`;
  if (v !== null && typeof v === 'object') {
    const keys = Object.keys(v).sort();
    return `{${keys.map((k) => `${JSON.stringify(k)}:${canonical(v[k])}`).join(',')}}`;
  }
  return JSON.stringify(v);
}

function settings() {
  const env = process.env;
  const num = (name, dflt) => {
    const v = env[name];
    if (v === undefined || v === '') return dflt;
    if (!/^\d+$/.test(v)) throw new Error(`${name}=${JSON.stringify(v)} is not a number`);
    return v;
  };
  const kept = [];
  for (const path of (env.VIBECHECK_SIM_REGRESSIONS ?? '').split(':').filter(Boolean)) {
    for (const line of readFileSync(path, 'utf8').split('\n')) {
      if (line.trim() === '') continue;
      const e = JSON.parse(line);
      if (e.id !== regressionId(e.property, e.replay)) {
        throw new Error(`${path}: id ${e.id} does not match its replay data`);
      }
      kept.push(e);
    }
  }
  return {
    base: num('VIBECHECK_SIM_SEED', '0'),
    cases: Number(num('VIBECHECK_SIM_CASES', '100')),
    report: env.VIBECHECK_SIM_REPORT,
    kept,
  };
}

let current = null;

/** Counts the case being run under `name`, for `--cover` rules. */
export function label(name) {
  if (current) current.add(String(name));
}

const message = (err) => (err instanceof Error ? err.message : String(err));

/**
 * Checks `predicate` on values from `arbitrary`. The predicate may be async,
 * throw, return false, or call `fc.pre` to discard a case. Throws with the
 * shrunk input when the property fails or a kept failure fails again.
 */
export async function check(name, arbitrary, predicate) {
  const s = settings();
  const seed = propertySeed(s.base, name);
  const lines = [{ t: 'start', property: name, runner: RUNNER, seed: String(seed), cases: s.cases }];
  const problems = [];
  for (const e of s.kept.filter((e) => e.property === name)) {
    const line = await replay(name, e, arbitrary, predicate);
    if (line.outcome !== 'pass') problems.push(`kept failure ${e.id} (${e.input}): ${line.message ?? line.outcome}`);
    lines.push(line);
  }
  const tally = { passed: 0, failed: 0, discarded: 0, labels: {}, chain: chainStart(), checkpoints: {} };
  let generating = true;
  const prop = fc.asyncProperty(arbitrary, async (value) => {
    if (!generating) return run(predicate, value);
    const rendered = fc.stringify(value);
    const labels = new Set();
    let outcome;
    try {
      current = labels;
      outcome = await run(predicate, value);
    } catch (err) {
      outcome = err;
    } finally {
      current = null;
    }
    if (fc.PreconditionFailure.isFailure(outcome)) {
      tally.discarded += 1;
      throw outcome;
    }
    tally.chain = chainNext(tally.chain, rendered);
    const n = tally.passed + tally.failed + 1;
    if (isCheckpoint(n)) tally.checkpoints[String(n)] = tally.chain;
    for (const l of labels) tally.labels[l] = (tally.labels[l] ?? 0) + 1;
    if (outcome === true) {
      tally.passed += 1;
      return true;
    }
    tally.failed = 1;
    generating = false;
    if (outcome === false) throw new Error('the property returned false');
    throw outcome;
  });
  const details = await fc.check(prop, {
    seed: seed | 0,
    numRuns: s.cases,
    maxSkipsPerRun: 10,
  });
  if (details.failed && tally.failed === 0) {
    // fast-check gave up (too many discarded cases): no case failed, but
    // nothing was shown either. The command fails without a failure line.
    problems.push(`${name}: ${message(details.errorInstance ?? 'fast-check gave up')}`);
  } else if (details.failed) {
    const input = fc.stringify(details.counterexample?.[0]);
    const msg = message(details.errorInstance);
    lines.push({
      t: 'failure',
      property: name,
      seed: String(seed),
      case: tally.passed + 1,
      input,
      shrinks: details.numShrinks,
      replay: { seed: seed | 0, path: details.counterexamplePath },
      message: msg,
    });
    problems.push(`${name} failed on case ${tally.passed + 1} (seed ${seed}), shrunk in ${details.numShrinks} steps to:\n  ${input}\n  ${msg}`);
  }
  lines.push({
    t: 'end',
    property: name,
    passed: tally.passed,
    discarded: tally.discarded,
    failed: tally.failed,
    labels: tally.labels,
    digest: tally.chain,
    checkpoints: tally.checkpoints,
  });
  if (s.report) appendFileSync(s.report, lines.map((l) => JSON.stringify(l) + '\n').join(''));
  if (problems.length > 0) throw new Error(problems.join('\n'));
}

/** Runs the predicate; true for a pass, else the reason it did not pass. */
async function run(predicate, value) {
  try {
    const r = await predicate(value);
    return r === undefined || r === true ? true : false;
  } catch (err) {
    return err;
  }
}

async function replay(name, e, arbitrary, predicate) {
  const base = { t: 'regression', property: name, id: e.id };
  const r = e.replay ?? {};
  if (typeof r.seed !== 'number' || typeof r.path !== 'string') {
    return { ...base, outcome: 'fail', message: 'replay data is not a fast-check seed and path' };
  }
  let seen = null;
  let outcome = true;
  const prop = fc.asyncProperty(arbitrary, async (value) => {
    seen = fc.stringify(value);
    outcome = await run(predicate, value);
    if (outcome === true) return true;
    throw outcome === false ? new Error('the property returned false') : outcome;
  });
  await fc.check(prop, { seed: r.seed, path: r.path, numRuns: 1, endOnFailure: true });
  // A changed arbitrary can turn the same seed and path into another input;
  // then the kept failure is not being replayed at all.
  if (seen !== e.input) {
    return { ...base, outcome: 'fail', message: `replay built ${seen}, not the kept input ${e.input}` };
  }
  if (fc.PreconditionFailure.isFailure(outcome)) return { ...base, outcome: 'discard' };
  if (outcome === true) return { ...base, outcome: 'pass' };
  return { ...base, outcome: 'fail', message: outcome === false ? 'the property returned false' : message(outcome) };
}
