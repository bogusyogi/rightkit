import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { SqliteD1 } from '../../dist/selfhost/sqlite-d1.js';
import { applyMigrations, readMigrations } from '../../dist/selfhost/migrate.js';
import { MIGRATIONS_DIR } from './harness.mjs';

/** A fresh shard file with one table, removed afterwards. */
async function withShard(fn) {
  const dir = await mkdtemp(join(tmpdir(), 'rk-sync-adapter-'));
  const db = new SqliteD1(join(dir, 'shard.sqlite'));
  try {
    db.execScript('CREATE TABLE t (k TEXT PRIMARY KEY, v BLOB, n INTEGER)');
    await fn(db);
  } finally {
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
}

test('bind, first, all and run follow the D1 result shapes', async () => {
  await withShard(async (db) => {
    const ins = await db.prepare('INSERT INTO t (k, v, n) VALUES (?1, ?2, ?3)').bind('a', new Uint8Array([1, 2, 3]), 7).run();
    assert.equal(ins.meta.changes, 1);

    const row = await db.prepare('SELECT k, v, n FROM t WHERE k = ?1').bind('a').first();
    assert.equal(row.k, 'a');
    assert.deepEqual(Array.from(row.v), [1, 2, 3]);
    assert.equal(row.n, 7);
    assert.equal(await db.prepare('SELECT n FROM t WHERE k = ?1').bind('a').first('n'), 7);
    assert.equal(await db.prepare('SELECT n FROM t WHERE k = ?1').bind('missing').first(), null);
    assert.deepEqual((await db.prepare('SELECT k FROM t WHERE k = ?1').bind('missing').all()).results, []);

    // undefined binds NULL and a boolean binds 0 or 1.
    await db.prepare('INSERT INTO t (k, v, n) VALUES (?1, ?2, ?3)').bind('b', undefined, true).run();
    const b = await db.prepare('SELECT v, n FROM t WHERE k = ?1').bind('b').first();
    assert.equal(b.v, null);
    assert.equal(b.n, 1);

    // An ArrayBuffer is stored as a BLOB.
    await db.prepare('INSERT INTO t (k, v, n) VALUES (?1, ?2, ?3)').bind('c', new Uint8Array([9, 8]).buffer, 0).run();
    assert.deepEqual(Array.from(await db.prepare('SELECT v FROM t WHERE k = ?1').bind('c').first('v')), [9, 8]);

    // A statement stays unbound; bind returns a new one each time.
    const stmt = db.prepare('SELECT k FROM t WHERE k = ?1');
    assert.equal(await stmt.bind('a').first('k'), 'a');
    assert.equal(await stmt.bind('b').first('k'), 'b');

    // RETURNING rows come back through all(); an UPDATE that matches nothing changes nothing.
    const ret = await db.prepare('INSERT INTO t (k, n) VALUES (?1, ?2) RETURNING k').bind('r', 5).all();
    assert.equal(ret.results.length, 1);
    assert.equal(ret.results[0].k, 'r');
    const miss = await db.prepare('UPDATE t SET n = 1 WHERE k = ?1').bind('nope').run();
    assert.equal(miss.meta.changes, 0);
  });
});

test('a statement with fewer bound values than it names is refused', async () => {
  await withShard(async (db) => {
    await assert.rejects(() => db.prepare('SELECT ?2 AS x').bind(1).first());
  });
});

test('a batch runs in order inside one transaction, and a failure rolls the whole batch back', async () => {
  await withShard(async (db) => {
    await db.prepare('INSERT INTO t (k, n) VALUES (?1, ?2)').bind('a', 1).run();

    // Each statement sees the effects of the ones before it.
    const results = await db.batch([
      db.prepare('INSERT INTO t (k, n) VALUES (?1, ?2)').bind('e', 3),
      db.prepare('SELECT COUNT(*) AS c FROM t WHERE k = ?1').bind('e'),
    ]);
    assert.equal(results[0].meta.changes, 1);
    assert.equal(results[1].results[0].c, 1);

    // The first statement succeeds, the second hits the primary key: nothing from the batch remains.
    await assert.rejects(() =>
      db.batch([
        db.prepare('INSERT INTO t (k, n) VALUES (?1, ?2)').bind('d', 4),
        db.prepare('INSERT INTO t (k, n) VALUES (?1, ?2)').bind('a', 2),
      ]),
    );
    assert.equal(await db.prepare('SELECT n FROM t WHERE k = ?1').bind('d').first(), null);
    assert.equal(await db.prepare('SELECT n FROM t WHERE k = ?1').bind('a').first('n'), 1);

    // The connection is usable after a rollback.
    await db.batch([db.prepare('INSERT INTO t (k, n) VALUES (?1, ?2)').bind('f', 6)]);
    assert.equal(await db.prepare('SELECT n FROM t WHERE k = ?1').bind('f').first('n'), 6);
  });
});

test('migrations apply once per shard, are recorded, and a failing one leaves the shard unchanged', async () => {
  const dir = await mkdtemp(join(tmpdir(), 'rk-sync-migrate-'));
  const db = new SqliteD1(join(dir, 'm.sqlite'));
  try {
    const migrations = await readMigrations(MIGRATIONS_DIR);
    assert.deepEqual(
      migrations.map((m) => m.name.slice(0, 4)),
      ['0001', '0002', '0003', '0004', '0005'],
    );
    assert.equal(applyMigrations(db, migrations, 1).length, 5);
    assert.deepEqual(applyMigrations(db, migrations, 2), []);
    const tables = db.raw
      .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('v2_log', 'v2_deployment_owner')")
      .all();
    assert.equal(tables.length, 2);

    const broken = [{ name: '9999_broken.sql', sql: 'CREATE TABLE half_done (a INTEGER); THIS IS NOT SQL;' }];
    assert.throws(() => applyMigrations(db, broken, 3), /9999_broken\.sql did not apply/);
    const half = db.raw.prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name = 'half_done'").all();
    assert.equal(half.length, 0);
    const recorded = db.raw.prepare("SELECT name FROM schema_migrations WHERE name = '9999_broken.sql'").all();
    assert.equal(recorded.length, 0);
  } finally {
    db.close();
    await rm(dir, { recursive: true, force: true });
  }
});
