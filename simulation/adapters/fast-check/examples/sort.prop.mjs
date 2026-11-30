// A sample property suite for `vibecheck-sim run -- node examples/sort.prop.mjs`.
import fc from 'fast-check';
import { check, label } from '../index.mjs';

await check('sort-is-ordered', fc.array(fc.integer(), { maxLength: 50, size: 'max' }), (xs) => {
  label(xs.length > 10 ? 'long' : 'short');
  const s = [...xs].sort((a, b) => a - b);
  return s.every((v, i) => i === 0 || s[i - 1] <= v);
});
