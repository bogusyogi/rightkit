// Shard routing, per-tenant isolation across shards, erase on every shard and the batched save.
import test from 'node:test';
import assert from 'node:assert/strict';
import { config } from '../../dist/env.js';
import { prepareZone, saveRecords } from '../../dist/records.js';
import { allShards, shardBinding, shardCount, shardIndex } from '../../dist/shards.js';
import { b64, CONFIRM, match, rec, startV1, Z } from './v1-fixtures.mjs';

async function perShard(env, sql, ...args) {
  const counts = [];
  for (const { db } of allShards(env)) counts.push((await db.prepare(sql).bind(...args).first()).c);
  return counts;
}

/** An account id whose home shard is `index`. */
async function accountOnShard(env, index, app = 'heardright') {
  for (let i = 0; i < 10_000; i++) {
    const id = `acct-s${index}-${i}`;
    if ((await shardIndex(app, id, shardCount(env))) === index) return id;
  }
  throw new Error('no account found for shard');
}

function principal(nowMs, accountId, app = 'heardright') {
  return { app, accountId, iat: Math.floor(nowMs / 1000) };
}

/** Wraps one shard so tests can count D1 statements and round trips. */
function counting(db) {
  const stats = { statements: 0, batches: 0 };
  const wrapped = {
    prepare: (q) => db.prepare(q),
    batch: (s) => {
      stats.batches++;
      stats.statements += s.length;
      return db.batch(s);
    },
  };
  return { db: wrapped, stats };
}

test('is deterministic and equals SHA-256(app|account) mod N', async () => {
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', new TextEncoder().encode('heardright|acct-fixed')));
  const first32 = ((digest[0] << 24) | (digest[1] << 16) | (digest[2] << 8) | digest[3]) >>> 0;
  for (const count of [1, 2, 3, 4, 7, 64]) {
    const expected = count === 1 ? 0 : first32 % count;
    assert.equal(await shardIndex('heardright', 'acct-fixed', count), expected);
    assert.equal(await shardIndex('heardright', 'acct-fixed', count), expected);
  }
});

test('uses every shard, and the app is part of the key', async () => {
  const seen = new Set();
  for (let i = 0; i < 200; i++) seen.add(await shardIndex('heardright', `acct-${i}`, 4));
  assert.deepStrictEqual([...seen].sort(), [0, 1, 2, 3]);
  let differs = false;
  for (let i = 0; i < 50 && !differs; i++) {
    differs = (await shardIndex('heardright', `acct-${i}`, 4)) !== (await shardIndex('otherapp', `acct-${i}`, 4));
  }
  assert.equal(differs, true);
});

test('routes the same tenant to the same shard on every request', async (t) => {
  const { env, client, shardOf } = await startV1(t);
  const id = 'route-tenant';
  const api = await client({ sub: id });
  await api.prepare();
  await api.save(Z, 'overwrite', [rec('a')]);
  await api.save(Z, 'overwrite', [rec('b')]);
  const counts = await perShard(env, 'SELECT COUNT(*) AS c FROM records WHERE account_id = ?1', id);
  const home = await shardOf(id);
  assert.equal(counts[home], 2);
  assert.equal(
    counts.reduce((a, b) => a + b, 0),
    2,
  );
});

test('fails loudly when a shard binding is missing', async (t) => {
  const { env } = await startV1(t);
  const broken = { ...env, SHARD_COUNT: '5' };
  assert.throws(() => shardBinding(broken, 4), /DB_4/);
});

test('reads plan and shard configuration from env', () => {
  const env = { SHARD_COUNT: '4', CF_PLAN: 'free' };
  match(config({ ...env, CF_PLAN: 'free' }), { shardCount: 4, maxSaveRecords: 40, queryBudget: 50 });
  match(config({ ...env, CF_PLAN: 'paid' }), { maxSaveRecords: 100, queryBudget: 1000 });
  assert.equal(config({ ...env, CF_PLAN: 'paid', MAX_SAVE_RECORDS: '7' }).maxSaveRecords, 7);
  assert.equal(config({ ...env, MAX_SAVE_RECORDS: '500' }).maxSaveRecords, 100);
  assert.equal(config({ ...env, CF_PLAN: undefined, MAX_SAVE_RECORDS: 'x' }).maxSaveRecords, 40);
  assert.equal(config({ ...env, SHARD_COUNT: '1000' }).shardCount, 64);
});

test('keeps each tenant in its own shard, with one tenant per shard visible only to itself', async (t) => {
  const { env, client } = await startV1(t);
  const apis = [];
  const ids = [];
  for (let s = 0; s < shardCount(env); s++) {
    const id = await accountOnShard(env, s);
    ids.push(id);
    const api = await client({ sub: id });
    await api.prepare();
    await api.save(Z, 'overwrite', [rec(`only-${s}`)]);
    apis.push(api);
  }
  assert.equal(ids.length, 4);
  for (let s = 0; s < ids.length; s++) {
    const counts = await perShard(env, 'SELECT COUNT(*) AS c FROM records WHERE account_id = ?1', ids[s]);
    assert.deepStrictEqual(
      counts,
      ids.map((_, i) => (i === s ? 1 : 0)),
    );
    const feed = (await apis[s].changes(Z)).body.records.map((r) => r.name);
    assert.deepStrictEqual(feed, [`only-${s}`]);
  }
});

test('keeps the rate limit and erase marker on the home shard only', async (t) => {
  const { env, client } = await startV1(t);
  const id = await accountOnShard(env, 2);
  const api = await client({ sub: id });
  await api.prepare();
  const limits = await perShard(env, 'SELECT COUNT(*) AS c FROM rate_limits WHERE account_id = ?1', id);
  assert.deepStrictEqual(limits, [0, 0, 1, 0]);
  await api.call('DELETE', '/v1/sync/account', undefined, CONFIRM);
  const markers = await perShard(env, 'SELECT COUNT(*) AS c FROM erased_accounts WHERE account_id = ?1', id);
  assert.deepStrictEqual(markers, [0, 0, 1, 0]);
});

test('erases the account on every shard, including strays, and leaves other shards alone', async (t) => {
  const { env, client } = await startV1(t);
  const mine = await accountOnShard(env, 1);
  const neighbour = await accountOnShard(env, 3);
  const a = await client({ sub: mine });
  const b = await client({ sub: neighbour });
  await a.prepare();
  await b.prepare();
  await a.save(Z, 'overwrite', [rec('one'), rec('two')]);
  await b.save(Z, 'overwrite', [rec('keep')]);

  // A stray copy of the account on a non-home shard (what a changed SHARD_COUNT would leave behind).
  const stray = shardBinding(env, 0);
  await stray.batch([
    stray.prepare("INSERT INTO zones (app, account_id, zone, last_seq, floor_seq, created_at) VALUES ('heardright', ?1, 'old', 1, 0, 0)").bind(mine),
    stray
      .prepare(
        `INSERT INTO records (app, account_id, zone, name, type, seq, version, updated_at, enc, size_bytes, created_at)
         VALUES ('heardright', ?1, 'old', 'stray', 'T', 1, 1, 1, X'01', 1, 0)`,
      )
      .bind(mine),
  ]);

  const res = await a.call('DELETE', '/v1/sync/account', undefined, CONFIRM);
  assert.equal(res.status, 200);
  assert.deepStrictEqual(res.body.erased, { records: 3, zones: 2, blobs: 0, log_ops: 0 });

  assert.deepStrictEqual(await perShard(env, 'SELECT COUNT(*) AS c FROM records WHERE account_id = ?1', mine), [0, 0, 0, 0]);
  assert.deepStrictEqual(await perShard(env, 'SELECT COUNT(*) AS c FROM zones WHERE account_id = ?1', mine), [0, 0, 0, 0]);
  assert.deepStrictEqual(await perShard(env, 'SELECT COUNT(*) AS c FROM records WHERE account_id = ?1', neighbour), [0, 0, 0, 1]);
  assert.deepStrictEqual(
    (await b.changes(Z)).body.records.map((r) => r.name),
    ['keep'],
  );

  // Retryable and idempotent with the now-revoked token.
  const again = await a.call('DELETE', '/v1/sync/account', undefined, CONFIRM);
  assert.deepStrictEqual(again.body.erased, { records: 0, zones: 0, blobs: 0, log_ops: 0 });
});

test('returns per-record outcomes in order from one write batch, with contiguous seq', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'batch-order' });
  await api.prepare();
  await api.save(Z, 'if_server_unchanged', [rec('exists')]);
  const out = await api.save(Z, 'if_server_unchanged', [
    rec('new-1'),
    rec('exists'), // no tag but it exists: conflict
    { name: 'bad name', type: 'Transcript', updated_at: 1 }, // invalid
    rec('new-2'),
    rec('new-1'), // duplicate within the save
    rec('ghost', { change_tag: '9' }), // tag for a missing record: conflict
    rec('new-3'),
  ]);
  assert.deepStrictEqual(
    out.outcomes.map((o) => o.status),
    ['ok', 'conflict', 'error', 'ok', 'error', 'conflict', 'ok'],
  );
  assert.deepStrictEqual(
    out.outcomes.map((o) => o.name),
    ['new-1', 'exists', 'bad name', 'new-2', 'new-1', 'ghost', 'new-3'],
  );
  match(out.outcomes[4], { code: 'invalid_record' });
  match(out.outcomes[1].server_record, { name: 'exists', change_tag: '1' });
  // The earlier save used seq 1; only the three accepted writes consume seq 2..4.
  assert.deepStrictEqual([out.outcomes[0].seq, out.outcomes[3].seq, out.outcomes[6].seq], [2, 3, 4]);
  const feed = await api.changes(Z);
  assert.equal(feed.body.new_token, '4');
  assert.deepStrictEqual(
    feed.body.records.map((r) => r.name),
    ['exists', 'new-1', 'new-2', 'new-3'],
  );
});

test('lets exactly one of two concurrent blind inserts win and reports the other as a conflict', async (t) => {
  const { client } = await startV1(t);
  const a = await client({ sub: 'race-tenant' });
  const b = await client({ sub: 'race-tenant' });
  await a.prepare();
  const [x, y] = await Promise.all([
    a.save(Z, 'if_server_unchanged', [rec('same', { enc: b64('from-a') })]),
    b.save(Z, 'if_server_unchanged', [rec('same', { enc: b64('from-b') })]),
  ]);
  const statuses = [x.outcomes[0].status, y.outcomes[0].status].sort();
  assert.deepStrictEqual(statuses, ['conflict', 'ok']);
  const loser = x.outcomes[0].status === 'conflict' ? x : y;
  match(loser.outcomes[0].server_record, { name: 'same', change_tag: '1' });
});

test('saves the plan maximum in two write round trips with N + 4 statements (free: 40)', async (t) => {
  const { h, env, shardOf } = await startV1(t);
  const id = 'free40-tenant';
  const p = principal(h.clock.now, id);
  await prepareZone(env, p, Z, h.clock.now);
  const home = await shardOf(id);
  const { db, stats } = counting(shardBinding(env, home));
  const wrapped = { ...env, [`DB_${home}`]: db };
  const records = Array.from({ length: 40 }, (_, i) => rec(`r${i}`));
  const out = await saveRecords(wrapped, p, Z, { policy: 'overwrite', records }, h.clock.now);
  assert.equal(
    out.outcomes.every((o) => o.status === 'ok'),
    true,
  );
  assert.deepStrictEqual(
    out.outcomes.map((o) => o.seq),
    Array.from({ length: 40 }, (_, i) => i + 1),
  );
  assert.equal(stats.batches, 2); // prefetch, then writes plus the seq bump
  assert.equal(stats.statements, 3 + 40 + 1);
  const last = await shardBinding(env, home).prepare('SELECT last_seq FROM zones WHERE account_id = ?1').bind(id).first();
  assert.equal(last.last_seq, 40);
});

test('refuses a save above the plan maximum and accepts 100 on the paid plan', async (t) => {
  const { h, env } = await startV1(t);
  const p = principal(h.clock.now, 'cap-tenant');
  await prepareZone(env, p, Z, h.clock.now);
  const save = (settings, records) => saveRecords(settings, p, Z, { policy: 'overwrite', records }, h.clock.now);
  const records = Array.from({ length: 41 }, (_, i) => rec(`r${i}`));
  await assert.rejects(save(env, records), { status: 400, code: 'bad_batch' });
  const custom = { ...env, MAX_SAVE_RECORDS: '3' };
  await assert.rejects(save(custom, records.slice(0, 4)), { code: 'bad_batch' });

  const paid = { ...env, CF_PLAN: 'paid' };
  const hundred = Array.from({ length: 100 }, (_, i) => rec(`p${i}`));
  const out = await save(paid, hundred);
  assert.equal(out.outcomes.filter((o) => o.status === 'ok').length, 100);
  // 101 is still above the protocol maximum on any plan.
  await assert.rejects(save(paid, [...hundred, rec('extra')]), { code: 'bad_batch' });
});

test('updates with a tag inside a batch and keeps tag and seq in step', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'update-tenant' });
  await api.prepare();
  await api.save(Z, 'overwrite', [rec('a'), rec('b')]);
  const out = await api.save(Z, 'if_server_unchanged', [
    rec('a', { change_tag: '1', updated_at: 2_000 }),
    rec('b', { change_tag: '7' }), // stale
  ]);
  match(out.outcomes[0], { status: 'ok', change_tag: '2', seq: 3 });
  match(out.outcomes[1], { status: 'conflict', server_record: { change_tag: '1' } });
});
