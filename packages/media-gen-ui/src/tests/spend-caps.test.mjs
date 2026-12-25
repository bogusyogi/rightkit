import test from 'node:test';
import assert from 'node:assert/strict';
import { parseSpendCapUsd } from '../lib/spend-caps.ts';

test('an empty cap field is no amount, never zero', () => {
  assert.deepEqual(parseSpendCapUsd(''), { ok: true, usd: null });
  assert.deepEqual(parseSpendCapUsd('   '), { ok: true, usd: null });
  assert.deepEqual(parseSpendCapUsd(undefined), { ok: true, usd: null });
  assert.deepEqual(parseSpendCapUsd(null), { ok: true, usd: null });
});

test('a typed zero stays zero', () => {
  assert.deepEqual(parseSpendCapUsd('0'), { ok: true, usd: 0 });
  assert.deepEqual(parseSpendCapUsd(' 0.00 '), { ok: true, usd: 0 });
});

test('plain decimals parse to their amount', () => {
  assert.deepEqual(parseSpendCapUsd('10'), { ok: true, usd: 10 });
  assert.deepEqual(parseSpendCapUsd('2.50'), { ok: true, usd: 2.5 });
  assert.deepEqual(parseSpendCapUsd('.5'), { ok: true, usd: 0.5 });
  assert.deepEqual(parseSpendCapUsd('7.'), { ok: true, usd: 7 });
});

test('junk is refused, not read as a number', () => {
  for (const junk of ['abc', '12abc', '-1', '1e3', 'NaN', 'Infinity', '10,5', '$10', '1.2.3', '+5']) {
    const r = parseSpendCapUsd(junk);
    assert.equal(r.ok, false, `${junk} must be refused`);
    assert.equal(typeof r.error, 'string');
  }
});

test('an amount too large to be finite is refused', () => {
  assert.equal(parseSpendCapUsd(`1${'0'.repeat(400)}`).ok, false);
});
