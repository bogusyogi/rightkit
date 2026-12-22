import test from 'node:test';
import assert from 'node:assert/strict';
import { b64Of, DAY_MS, startHarness, synth, T0 } from './harness.mjs';

test('the scheduled run drops an expired tombstone body from R2 and keeps the tombstone row', async (t) => {
  const h = await startHarness(t);
  const token = await h.token('frank');
  assert.equal((await h.call('POST', '/v1/sync/zones/vault', { token })).status, 200);
  const tombstone = { name: 'gone', type: 'note', updated_at: T0, deleted_at: T0, enc: b64Of(synth(100)) };
  const saved = await h.call('POST', '/v1/sync/zones/vault/save', { token, body: { policy: 'overwrite', records: [tombstone] } });
  assert.equal(saved.json.outcomes[0].status, 'ok');
  assert.equal((await h.store.env.BLOBS.list({ prefix: 'rightpass/frank/' })).objects.length, 1);

  // Ninety-one days on, the tombstone is past TOMBSTONE_COMPACT_DAYS (90): the cron run drops its R2 body only.
  h.clock.now = T0 + 91 * DAY_MS;
  await h.running.runScheduled();
  assert.equal((await h.store.env.BLOBS.list({ prefix: 'rightpass/frank/' })).objects.length, 0);
  const later = await h.token('frank');
  const row = await h.call('GET', '/v1/sync/zones/vault/records/gone', { token: later });
  assert.equal(row.status, 200);
  assert.equal(row.json.record.deleted_at, T0);
  assert.equal(row.json.record.enc, null);
});

test('a young tombstone keeps its body when the scheduled run goes by', async (t) => {
  const h = await startHarness(t);
  const token = await h.token('gus');
  assert.equal((await h.call('POST', '/v1/sync/zones/vault', { token })).status, 200);
  const tombstone = { name: 'recent', type: 'note', updated_at: T0, deleted_at: T0, enc: b64Of(synth(100)) };
  await h.call('POST', '/v1/sync/zones/vault/save', { token, body: { policy: 'overwrite', records: [tombstone] } });
  h.clock.now = T0 + DAY_MS;
  await h.running.runScheduled();
  assert.equal((await h.store.env.BLOBS.list({ prefix: 'rightpass/gus/' })).objects.length, 1);
});
