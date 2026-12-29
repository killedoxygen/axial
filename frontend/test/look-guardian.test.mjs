import assert from 'node:assert/strict';
import test from 'node:test';

import { harmoniousTilePalette } from '../src/ui/look-guardian.ts';

const accent = 140;

test('preserves an ordinary sampled palette', () => {
  assert.deepEqual(harmoniousTilePalette(accent, 42), [69, 83, 96, 187, 198, 204, 211]);
});

test('uses a deterministic evenly spaced fallback after bounded sampling is exhausted', () => {
  const first = harmoniousTilePalette(accent, 2);
  const second = harmoniousTilePalette(accent, 2);

  assert.deepEqual(first, second);
  assert.equal(first.length, 7);
  assert.deepEqual(first, [178, 185, 191, 198, 205, 212, 219]);
});
