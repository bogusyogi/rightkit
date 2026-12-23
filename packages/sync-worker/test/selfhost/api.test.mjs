// /v1 wire behaviour: routing, authentication, zones, saves, the change feed, large bodies, quota and rate limits.
import test from 'node:test';
import assert from 'node:assert/strict';
import { bytes, SECRET } from './harness.mjs';
import { b64, match, PREVIOUS_SECRET, rec, startV1, Z } from './v1-fixtures.mjs';

test('serves health without auth', async (t) => {
  const { h } = await startV1(t);
  const res = await h.call('GET', '/v1/sync/health');
  assert.equal(res.status, 200);
  assert.deepStrictEqual(res.json, { ok: true, protocol: 'rightkit-sync-http/1', max_save_records: 40 });
});

test('404s unknown routes and 405s wrong methods', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-routes' });
  assert.equal((await api.call('GET', '/v1/sync/nope')).status, 404);
  assert.equal((await api.call('GET', `/v1/sync/zones/${Z}`)).status, 405);
});

test('rejects an invalid zone name', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-zone-name' });
  assert.equal((await api.call('POST', '/v1/sync/zones/bad%20zone')).body.error.code, 'bad_zone');
});

test('requires a bearer token', async (t) => {
  const { h } = await startV1(t);
  assert.equal((await h.call('GET', `/v1/sync/zones/${Z}/changes`)).status, 401);
});

/** A token with any header or claim wrong, signed with the current key. */
async function mint(nowMs, { alg = 'HS256', aud = 'rightkit-sync', scp = 'sync', iatOffset = 0, lifetime = 3600 }) {
  const iat = Math.floor(nowMs / 1000) + iatOffset;
  const part = (value) => Buffer.from(JSON.stringify(value)).toString('base64url');
  const input = `${part({ alg, typ: 'JWT' })}.${part({ sub: 'acct-1', app: 'heardright', aud, scp, iat, exp: iat + lifetime })}`;
  const key = await crypto.subtle.importKey('raw', bytes(SECRET), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const signature = await crypto.subtle.sign('HMAC', key, bytes(input));
  return `${input}.${Buffer.from(signature).toString('base64url')}`;
}

test('rejects other algorithms, audiences, scopes and expired or future tokens', async (t) => {
  const { h } = await startV1(t);
  for (const options of [
    { alg: 'none' },
    { aud: 'other' },
    { scp: 'admin' },
    { iatOffset: -7200, lifetime: 3600 },
    { iatOffset: 3600 },
    { lifetime: 3 * 24 * 3600 },
  ]) {
    const token = await mint(h.clock.now, options);
    const res = await h.call('GET', `/v1/sync/zones/${Z}/changes`, { token });
    assert.equal(res.status, 401, JSON.stringify(options));
  }
});

test('accepts a token signed with the previous key (rotation)', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-rotation', secret: PREVIOUS_SECRET });
  assert.equal((await api.call('POST', `/v1/sync/zones/${Z}`)).status, 200);
});

test('prepare is idempotent', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-prepare' });
  assert.deepStrictEqual((await api.call('POST', `/v1/sync/zones/${Z}`)).body, { zone: Z, created: true });
  assert.deepStrictEqual((await api.call('POST', `/v1/sync/zones/${Z}`)).body, { zone: Z, created: false });
});

test('caps zones per account', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-zone-cap' });
  for (let i = 0; i < 16; i++) assert.equal((await api.call('POST', `/v1/sync/zones/z${i}`)).status, 200);
  // 16 prepares use 16 of 25 rate-limit units; the 17th is still inside the budget.
  const res = await api.call('POST', '/v1/sync/zones/z16');
  assert.equal(res.status, 403);
  assert.equal(res.body.error.code, 'zone_limit');
});

test('answers 404 zone_missing before prepare', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-zone-missing' });
  assert.equal((await api.changes(Z)).status, 404);
  assert.equal((await api.call('GET', `/v1/sync/zones/${Z}/records/a`)).body.error.code, 'zone_missing');
  assert.equal((await api.call('POST', `/v1/sync/zones/${Z}/save`, { policy: 'overwrite', records: [] })).status, 404);
});

test('inserts, then refuses a blind insert over an existing record', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-blind' });
  await api.prepare();
  const first = await api.save(Z, 'if_server_unchanged', [rec('r1')]);
  match(first.outcomes[0], { name: 'r1', status: 'ok', change_tag: '1', seq: 1 });
  const second = await api.save(Z, 'if_server_unchanged', [rec('r1', { updated_at: 2_000 })]);
  assert.equal(second.outcomes[0].status, 'conflict');
  match(second.outcomes[0].server_record, { name: 'r1', change_tag: '1', updated_at: 1_000 });
});

test('updates with the right tag and bumps tag and seq', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-tag' });
  await api.prepare();
  await api.save(Z, 'if_server_unchanged', [rec('r1')]);
  const out = await api.save(Z, 'if_server_unchanged', [rec('r1', { change_tag: '1', updated_at: 2_000 })]);
  match(out.outcomes[0], { status: 'ok', change_tag: '2', seq: 2 });
});

test('conflicts on a stale tag and on a tag for a missing record', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-stale' });
  await api.prepare();
  await api.save(Z, 'if_server_unchanged', [rec('r1')]);
  await api.save(Z, 'if_server_unchanged', [rec('r1', { change_tag: '1' })]);
  const stale = await api.save(Z, 'if_server_unchanged', [rec('r1', { change_tag: '1' }), rec('ghost', { change_tag: '4' })]);
  match(stale.outcomes[0], { status: 'conflict', server_record: { change_tag: '2' } });
  assert.deepStrictEqual(stale.outcomes[1], { name: 'ghost', status: 'conflict', server_record: null });
});

test('overwrite replaces with a tombstone and keeps working for new names', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-overwrite' });
  await api.prepare();
  await api.save(Z, 'overwrite', [rec('r1')]);
  const out = await api.save(Z, 'overwrite', [{ name: 'r1', type: 'Transcript', updated_at: 5_000, deleted_at: 5_000, enc: null }]);
  match(out.outcomes[0], { status: 'ok', change_tag: '2' });
  const got = await api.call('GET', `/v1/sync/zones/${Z}/records/r1`);
  match(got.body.record, { name: 'r1', deleted_at: 5_000, enc: null, updated_at: 5_000 });
});

test('returns per-record errors without failing the batch', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-errors' });
  await api.prepare();
  const out = await api.save(Z, 'overwrite', [
    rec('ok'),
    { name: 'bad name!', type: 'Transcript', updated_at: 1 },
    rec('badb64', { enc: '***' }),
    rec('badtime', { updated_at: -4 }),
  ]);
  assert.deepStrictEqual(
    out.outcomes.map((o) => o.status),
    ['ok', 'error', 'error', 'error'],
  );
  assert.equal(out.outcomes[1].code, 'invalid_record');
});

test('validates the request shape', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-shape' });
  await api.prepare();
  const save = (body) => api.call('POST', `/v1/sync/zones/${Z}/save`, body);
  assert.equal((await save({ policy: 'nope', records: [] })).body.error.code, 'bad_policy');
  assert.equal((await save({ policy: 'overwrite', records: 'x' })).body.error.code, 'bad_batch');
});

test('stores ciphertext verbatim (opaque to the server)', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-verbatim' });
  await api.prepare();
  const data = Uint8Array.from([0, 255, 1, 254, 128, 7]);
  await api.save(Z, 'overwrite', [rec('bin', { enc: b64(data) })]);
  const got = await api.call('GET', `/v1/sync/zones/${Z}/records/bin`);
  assert.equal(got.body.record.enc, b64(data));
});

test('pages in seq order with an opaque cursor and reports more_coming', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-pages' });
  await api.prepare();
  await api.save(Z, 'overwrite', [rec('a'), rec('b'), rec('c')]);
  const p1 = await api.changes(Z, undefined, 2);
  assert.deepStrictEqual(
    p1.body.records.map((r) => r.name),
    ['a', 'b'],
  );
  match(p1.body, { more_coming: true, new_token: '2', deleted_record_names: [] });
  const p2 = await api.changes(Z, p1.body.new_token, 2);
  assert.deepStrictEqual(
    p2.body.records.map((r) => r.name),
    ['c'],
  );
  match(p2.body, { more_coming: false, new_token: '3' });
  const p3 = await api.changes(Z, p2.body.new_token);
  match(p3.body, { records: [], more_coming: false, new_token: '3' });
});

test('moves a rewritten record to the head of the feed', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-rewrite' });
  await api.prepare();
  await api.save(Z, 'overwrite', [rec('a'), rec('b')]);
  await api.save(Z, 'overwrite', [rec('a', { updated_at: 9_000 })]);
  const page = await api.changes(Z, 2);
  assert.deepStrictEqual(
    page.body.records.map((r) => r.name),
    ['a'],
  );
});

test('answers 410 token_expired for malformed or future cursors, accepts 0', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-cursor' });
  await api.prepare();
  await api.save(Z, 'overwrite', [rec('a')]);
  assert.equal((await api.changes(Z, 'abc')).status, 410);
  assert.equal((await api.changes(Z, 99)).body.error.code, 'token_expired');
  assert.equal((await api.changes(Z, 0)).status, 200);
});

test('rejects a bad limit', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-limit' });
  await api.prepare();
  assert.equal((await api.changes(Z, undefined, 0)).status, 400);
});

test('spills large bodies to R2, serves them back and cleans up replaced objects', async (t) => {
  const { client, dbOf, env } = await startV1(t);
  const account = 'acct-spill';
  const api = await client({ sub: account });
  await api.prepare();
  const big = new Uint8Array(70_000).fill(7);
  await api.save(Z, 'overwrite', [rec('big', { enc: b64(big) })]);
  const stored = await (await dbOf(account))
    .prepare('SELECT enc, r2_key FROM records WHERE account_id = ?1 AND name = ?2')
    .bind(account, 'big')
    .first();
  assert.equal(stored?.enc, null);
  assert.ok(stored?.r2_key);
  assert.notEqual(await env.BLOBS.head(stored.r2_key), null);

  const page = await api.changes(Z);
  assert.equal(page.body.records[0].enc, b64(big));

  const bigger = new Uint8Array(71_000).fill(8);
  await api.save(Z, 'overwrite', [rec('big', { enc: b64(bigger) })]);
  assert.equal(await env.BLOBS.head(stored.r2_key), null);
  const listed = await env.BLOBS.list({ prefix: `heardright/${account}/` });
  assert.equal(listed.objects.length, 1);
});

test('refuses a record over the size limit', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-huge' });
  await api.prepare();
  const huge = new Uint8Array(1_048_577);
  const out = await api.save(Z, 'overwrite', [rec('huge', { enc: b64(huge) })]);
  match(out.outcomes[0], { status: 'error', code: 'record_too_large' });
});

test('enforces the account storage cap, and lets tombstones through', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-quota' });
  await api.prepare();
  const chunk = new Uint8Array(200_000).fill(1);
  const first = await api.save(Z, 'overwrite', [rec('one', { enc: b64(chunk) })]);
  assert.equal(first.outcomes[0].status, 'ok');
  const second = await api.save(Z, 'overwrite', [rec('two', { enc: b64(chunk) })]);
  match(second.outcomes[0], { status: 'error', code: 'quota_exceeded' });
  const tomb = await api.save(Z, 'overwrite', [{ name: 'one', type: 'Transcript', updated_at: 2, deleted_at: 2 }]);
  assert.equal(tomb.outcomes[0].status, 'ok');
  const retry = await api.save(Z, 'overwrite', [rec('two', { enc: b64(chunk) })]);
  assert.equal(retry.outcomes[0].status, 'ok');
});

test('charges a save by its record count', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-charge' });
  await api.prepare();
  const records = Array.from({ length: 30 }, (_, i) => rec(`r${i}`));
  const res = await api.call('POST', `/v1/sync/zones/${Z}/save`, { policy: 'overwrite', records });
  assert.equal(res.status, 429);
});
