// Account erase, tombstone compaction and the wire shape (#147).
import test from 'node:test';
import assert from 'node:assert/strict';
import { compactTombstones, pruneHousekeeping } from '../../dist/compact.js';
import { allShards, QueryBudget } from '../../dist/shards.js';
import { DAY_MS } from './harness.mjs';
import { b64, CONFIRM, match, rec, startV1, Z } from './v1-fixtures.mjs';

async function count(dbOf, table, account) {
  const row = await (await dbOf(account)).prepare(`SELECT COUNT(*) AS c FROM ${table} WHERE account_id = ?1`).bind(account).first();
  return row.c;
}

async function floorOf(dbOf, account) {
  const row = await (await dbOf(account)).prepare('SELECT floor_seq FROM zones WHERE account_id = ?1').bind(account).first();
  return row.floor_seq;
}

test('requires the confirmation header', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-confirm' });
  const res = await api.call('DELETE', '/v1/sync/account');
  assert.equal(res.status, 400);
  assert.equal(res.body.error.code, 'confirmation_required');
});

test('wipes rows, zones and R2 bodies for that account only', async (t) => {
  const { client, dbOf, env } = await startV1(t);
  const mine = 'acct-mine';
  const other = 'acct-other';
  const a = await client({ sub: mine });
  const b = await client({ sub: other });
  await a.prepare();
  await a.prepare('second');
  await b.prepare();
  const big = new Uint8Array(70_000).fill(3);
  await a.save(Z, 'overwrite', [rec('one'), rec('big', { enc: b64(big) })]);
  await b.save(Z, 'overwrite', [rec('keep'), rec('keep-big', { enc: b64(big) })]);

  const res = await a.call('DELETE', '/v1/sync/account', undefined, CONFIRM);
  assert.equal(res.status, 200);
  assert.deepStrictEqual(res.body.erased, { records: 2, zones: 2, blobs: 1, log_ops: 0 });

  assert.equal(await count(dbOf, 'records', mine), 0);
  assert.equal(await count(dbOf, 'zones', mine), 0);
  assert.equal((await env.BLOBS.list({ prefix: `heardright/${mine}/` })).objects.length, 0);

  assert.equal(await count(dbOf, 'records', other), 2);
  assert.equal((await env.BLOBS.list({ prefix: `heardright/${other}/` })).objects.length, 1);
  assert.equal((await b.changes(Z)).body.records.length, 2);
});

test('revokes tokens issued before the erase but lets a new session start over', async (t) => {
  const { client } = await startV1(t);
  const id = 'acct-revoke';
  const old = await client({ sub: id });
  await old.prepare();
  await old.save(Z, 'overwrite', [rec('one')]);
  await old.call('DELETE', '/v1/sync/account', undefined, CONFIRM);

  const denied = await old.call('POST', `/v1/sync/zones/${Z}`);
  assert.equal(denied.status, 401);
  assert.equal(denied.body.error.code, 'token_revoked');

  // Issued after the erase (iat is whole seconds, so step past the erase second).
  const fresh = await client({ sub: id, iatOffset: 5 });
  await fresh.prepare();
  assert.deepStrictEqual((await fresh.changes(Z)).body.records, []);
});

test('is idempotent and retryable with the revoked token', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-retry' });
  await api.prepare();
  assert.equal((await api.call('DELETE', '/v1/sync/account', undefined, CONFIRM)).status, 200);
  const again = await api.call('DELETE', '/v1/sync/account', undefined, CONFIRM);
  assert.equal(again.status, 200);
  assert.deepStrictEqual(again.body.erased, { records: 0, zones: 0, blobs: 0, log_ops: 0 });
});

/**
 * live, recent-tomb (inline), old-inline-tomb (inline, old), old-big-tomb (old, body spilled to R2).
 * Compaction must keep every inline sealed body; only the R2 body of old-big-tomb can go.
 */
async function seed({ h, client }, id) {
  const api = await client({ sub: id });
  await api.prepare();
  const big = new Uint8Array(70_000).fill(9);
  const now = h.clock.now;
  const tomb = (name, age, enc) => ({ name, type: 'Transcript', updated_at: now - age, deleted_at: now - age, enc });
  await api.save(Z, 'overwrite', [
    rec('live'),
    tomb('recent-tomb', DAY_MS, b64('sealed-recent')),
    tomb('old-inline-tomb', 100 * DAY_MS, b64('sealed-old')),
    tomb('old-big-tomb', 100 * DAY_MS, b64(big)),
  ]);
  return { api, now };
}

test('keeps the sealed enc on tombstones and drops only the R2 body, raising the floor for that', async (t) => {
  const v1 = await startV1(t);
  const { env, dbOf } = v1;
  const id = 'acct-compact';
  const { api, now } = await seed(v1, id);
  assert.equal((await env.BLOBS.list({ prefix: `heardright/${id}/` })).objects.length, 1);
  const report = await compactTombstones(env, now);
  assert.equal(report.compacted, 2);
  assert.equal(report.blobsDeleted, 1);

  // SECURITY: an old tombstone with an inline body still carries its sealed enc.
  const read = async (name) => (await api.call('GET', `/v1/sync/zones/${Z}/records/${name}`)).body.record;
  match(await read('old-inline-tomb'), { name: 'old-inline-tomb', deleted_at: now - 100 * DAY_MS, enc: b64('sealed-old') });
  match(await read('old-big-tomb'), { name: 'old-big-tomb', deleted_at: now - 100 * DAY_MS, enc: null });
  assert.equal((await read('recent-tomb')).enc, b64('sealed-recent'));
  assert.equal((await read('live')).enc, b64('cipher:live'));

  assert.equal((await env.BLOBS.list({ prefix: `heardright/${id}/` })).objects.length, 0);
  assert.ok((await floorOf(dbOf, id)) > 0);
});

test('does not raise the floor when nothing a client holds changes', async (t) => {
  const { h, env, client, dbOf } = await startV1(t);
  const id = 'acct-no-floor';
  const api = await client({ sub: id });
  await api.prepare();
  const now = h.clock.now;
  await api.save(Z, 'overwrite', [
    { name: 'old-inline-tomb', type: 'Transcript', updated_at: now - 100 * DAY_MS, deleted_at: now - 100 * DAY_MS, enc: b64('sealed-old') },
  ]);
  const report = await compactTombstones(env, now);
  assert.equal(report.compacted, 1);
  assert.equal(report.zonesRaised, 0);
  assert.equal(await floorOf(dbOf, id), 0);
  assert.equal((await api.changes(Z, 1)).status, 200);
});

test('expires cursors below the floor, still serves cursors at or above it and full replays', async (t) => {
  const v1 = await startV1(t);
  const id = 'acct-floor';
  const { api, now } = await seed(v1, id);
  await compactTombstones(v1.env, now);
  const floor = await floorOf(v1.dbOf, id);

  const expired = await api.changes(Z, floor - 1);
  assert.equal(expired.status, 410);
  assert.equal(expired.body.error.code, 'token_expired');
  assert.equal((await api.changes(Z, floor)).status, 200);
  const replay = await api.changes(Z);
  assert.equal(replay.status, 200);
  assert.deepStrictEqual(replay.body.records.map((r) => r.name).sort(), ['live', 'old-big-tomb', 'old-inline-tomb', 'recent-tomb']);
  assert.equal((await api.changes(Z, 0)).status, 200);
});

test('is idempotent and a later rewrite clears the compacted mark', async (t) => {
  const v1 = await startV1(t);
  const id = 'acct-again';
  const { api, now } = await seed(v1, id);
  assert.equal((await compactTombstones(v1.env, now)).compacted, 2);
  assert.equal((await compactTombstones(v1.env, now)).compacted, 0);

  await api.save(Z, 'overwrite', [rec('old-big-tomb', { updated_at: now })]);
  const row = await (await v1.dbOf(id))
    .prepare('SELECT compacted_at, deleted_at FROM records WHERE account_id = ?1 AND name = ?2')
    .bind(id, 'old-big-tomb')
    .first();
  // SQLite rows have no prototype; compare their columns.
  assert.deepStrictEqual({ ...row }, { compacted_at: null, deleted_at: null });
});

test('visits every shard and stops at its D1 query budget, resuming on the next run', async (t) => {
  const { h, env } = await startV1(t);
  const now = h.clock.now;
  // One old tombstone per shard, written straight into each shard's tables.
  for (const { index, db } of allShards(env)) {
    const account = `compact-shard-${index}`;
    await db.batch([
      db.prepare("INSERT INTO zones (app, account_id, zone, last_seq, floor_seq, created_at) VALUES ('heardright', ?1, 'z', 1, 0, 0)").bind(account),
      db
        .prepare(
          `INSERT INTO records (app, account_id, zone, name, type, seq, version, updated_at, deleted_at, enc, r2_key, size_bytes, created_at)
           VALUES ('heardright', ?1, 'z', 'n', 'T', 1, 1, ?2, ?2, X'0102', NULL, 2, 0)`,
        )
        .bind(account, now - 100 * DAY_MS),
    ]);
  }
  // A budget of 1 statement cannot even select: nothing happens and the report says so.
  const starved = await compactTombstones(env, now, new QueryBudget(1));
  assert.equal(starved.compacted, 0);
  assert.equal(starved.budgetExhausted, true);
  // A full budget drains all four shards.
  const full = await compactTombstones(env, now);
  assert.equal(full.shardsVisited, allShards(env).length);
  assert.ok(full.compacted >= allShards(env).length);
  assert.equal(full.budgetExhausted, false);
});

test('runs from the scheduled handler path and prunes housekeeping rows', async (t) => {
  const { h, env } = await startV1(t);
  const now = h.clock.now;
  await env.DB_0.prepare('INSERT INTO rate_limits (app, account_id, window_start, count) VALUES (?1, ?2, ?3, 1)')
    .bind('heardright', 'hk', now - 2 * 3600_000)
    .run();
  await env.DB_0.prepare('INSERT INTO erased_accounts (app, account_id, erased_at) VALUES (?1, ?2, ?3), (?1, ?4, ?5)')
    .bind('heardright', 'hk-old', now - 8 * DAY_MS, 'hk-new', now - DAY_MS)
    .run();
  const pruned = await pruneHousekeeping(env, now);
  assert.ok(pruned.rateWindows >= 1);
  assert.equal(pruned.eraseMarkers, 1);
  const left = await env.DB_0.prepare("SELECT account_id FROM erased_accounts WHERE account_id IN ('hk-old','hk-new')").all();
  assert.deepStrictEqual(
    left.results.map((r) => r.account_id),
    ['hk-new'],
  );
});

test('the feed exposes only ordering metadata plus the opaque body', async (t) => {
  const { client } = await startV1(t);
  const api = await client({ sub: 'acct-shape' });
  await api.prepare();
  await api.save(Z, 'overwrite', [rec('x')]);
  const res = await api.call('GET', `/v1/sync/zones/${Z}/changes`);
  assert.deepStrictEqual(Object.keys(res.body.records[0]).sort(), ['change_tag', 'deleted_at', 'enc', 'name', 'seq', 'type', 'updated_at']);
});
