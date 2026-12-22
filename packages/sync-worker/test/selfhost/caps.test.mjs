import test from 'node:test';
import assert from 'node:assert/strict';
import { b64Of, recordOf, startHarness, synth, T0 } from './harness.mjs';

const sized = (name, n) => ({ name, type: 'note', updated_at: T0, enc: b64Of(synth(n)) });

test('the storage cap admits a save that reaches the limit and refuses one byte past it', async (t) => {
  const h = await startHarness(t, { source: { ACCOUNT_STORAGE_CAP_BYTES: '100' } });
  const token = await h.token('alice');
  assert.equal((await h.call('POST', '/v1/sync/zones/vault', { token })).status, 200);
  const save = (records) => h.call('POST', '/v1/sync/zones/vault/save', { token, body: { policy: 'overwrite', records } });

  let res = await save([sized('r1', 60)]);
  assert.equal(res.json.outcomes[0].status, 'ok');
  // 60 + 40 = 100: exactly at the cap is allowed.
  res = await save([sized('r2', 40)]);
  assert.equal(res.json.outcomes[0].status, 'ok');
  // One byte past the cap is refused, and the record is not stored.
  res = await save([sized('r3', 1)]);
  assert.equal(res.json.outcomes[0].status, 'error');
  assert.equal(res.json.outcomes[0].code, 'quota_exceeded');
  assert.equal(await h.countRows('records', 'alice'), 2);

  // Shrinking a record frees room, and the refused record then fits.
  res = await save([sized('r1', 0)]);
  assert.equal(res.json.outcomes[0].status, 'ok');
  res = await save([sized('r3', 1)]);
  assert.equal(res.json.outcomes[0].status, 'ok');
  assert.equal(await h.countRows('records', 'alice'), 3);
});

test('the rate limit admits the limit per window, refuses past it and stores nothing for a refused save', async (t) => {
  const h = await startHarness(t, { source: { RATE_LIMIT_PER_MINUTE: '5' } });
  const token = await h.token('dana');
  for (let i = 0; i < 5; i++) {
    assert.equal((await h.call('POST', '/v1/sync/zones/z', { token })).status, 200);
  }
  const over = await h.call('POST', '/v1/sync/zones/z', { token });
  assert.equal(over.status, 429);
  assert.equal(over.json.error.code, 'rate_limited');
  assert.ok(Number(over.headers.get('retry-after')) >= 1);

  // A save of six records costs six in this window, past the five admitted: refused whole.
  const records = Array.from({ length: 6 }, (_, i) => recordOf(`n${i}`, 'value'));
  const refused = await h.call('POST', '/v1/sync/zones/z/save', { token, body: { policy: 'overwrite', records } });
  assert.equal(refused.status, 429);
  assert.equal(await h.countRows('records', 'dana'), 0);

  // The next window admits requests again.
  h.clock.now = T0 + 60_000;
  const next = await h.call('GET', '/v1/sync/zones/z/changes?since=0', { token });
  assert.equal(next.status, 200);
  assert.deepEqual(next.json.records, []);
});
