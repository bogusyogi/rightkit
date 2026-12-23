import test from 'node:test';
import assert from 'node:assert/strict';
import { maskInputOf, startInputOf, withMaskParam, withStartParam } from '../lib/mask-params.ts';

test('mask param comes from the catalogue row, not a model name', () => {
  const row = { inputs: { mask: { param: 'mask_image_url' } } };
  assert.deepEqual(maskInputOf(row), { param: 'mask_image_url' });
  assert.equal(maskInputOf({ inputs: {} }), null);
  assert.deepEqual(withMaskParam({ a: 1 }, maskInputOf(row), '/x/m.png'), { a: 1, mask_image_url: '/x/m.png' });
  assert.deepEqual(withMaskParam({ a: 1 }, null, '/x/m.png'), { a: 1 });
});

test('start param sends the first reference as a single string, only without a reference list', () => {
  const row = { inputs: { start: { param: 'image_url' } } };
  const start = startInputOf(row);
  assert.deepEqual(start, { param: 'image_url' });
  assert.equal(startInputOf({ inputs: {} }), null);
  assert.deepEqual(withStartParam({ a: 1 }, start, ['/x/a.png', '/x/b.png'], false), { a: 1, image_url: '/x/a.png' });
  assert.deepEqual(withStartParam({ a: 1 }, start, ['/x/a.png'], true), { a: 1 });
  assert.deepEqual(withStartParam({ a: 1 }, start, [], false), { a: 1 });
  assert.deepEqual(withStartParam({ a: 1 }, null, ['/x/a.png'], false), { a: 1 });
});
