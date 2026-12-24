import test from 'node:test';
import assert from 'node:assert/strict';
import { buildParams } from '../lib/gen-params.ts';
import { parseGlossary } from '../lib/pipeline-workflows.ts';

const seedModel = { provider: 'p', model: 'm', kind: 'image', settings: { seed: { param: 'seed' } } };

test('a seed up to 2^53 - 1 is sent exactly', () => {
  const r = buildParams(seedModel, { seed: '9007199254740991' });
  assert.deepEqual(r, { ok: true, params: { seed: 9007199254740991 } });
  const low = buildParams(seedModel, { seed: '-9007199254740991' });
  assert.deepEqual(low, { ok: true, params: { seed: -9007199254740991 } });
});

test('a seed above 2^53 - 1 is refused, not rounded', () => {
  const r = buildParams(seedModel, { seed: '9007199254740993' });
  assert.equal(r.ok, false);
  assert.equal(buildParams(seedModel, { seed: '-9007199254740993' }).ok, false);
});

test('a glossary value keeps a later separator', () => {
  assert.deepEqual(parseGlossary('Time: 10:30'), [['Time', '10:30']]);
  assert.deepEqual(parseGlossary('a=b=c'), [['a', 'b=c']]);
  assert.deepEqual(parseGlossary('Voice: Pro'), [['Voice', 'Pro']]);
});

test('a glossary pair cuts at its first = when it has one, as the engine does', () => {
  assert.deepEqual(parseGlossary('a: b=c'), [['a: b', 'c']]);
  assert.deepEqual(parseGlossary('x=1; y: 2\nz=3'), [['x', '1'], ['y', '2'], ['z', '3']]);
});

test('a glossary pair with an empty side is dropped', () => {
  assert.deepEqual(parseGlossary('x=; =y; plain'), []);
});
