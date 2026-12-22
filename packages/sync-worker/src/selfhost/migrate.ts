import { readdir, readFile } from 'node:fs/promises';
import type { SqliteD1 } from './sqlite-d1.js';

/**
 * Runner for the same migrations `scripts/migrate.mjs` applies through wrangler. Each shard records the names it has
 * applied in `schema_migrations`; a migration runs once per shard, in its own transaction, so a failed one leaves that
 * shard as it was and the next start retries it.
 */

export interface Migration {
  name: string;
  sql: string;
}

const MIGRATION_FILE = /^\d{4}_[A-Za-z0-9_-]+\.sql$/;

/** The migration files of `dir`, in name order. Only files named NNNN_name.sql count. */
export async function readMigrations(dir: string): Promise<Migration[]> {
  const names = (await readdir(dir)).filter((n) => MIGRATION_FILE.test(n)).sort();
  const out: Migration[] = [];
  for (const name of names) {
    out.push({ name, sql: new TextDecoder().decode(await readFile(`${dir}/${name}`)) });
  }
  return out;
}

/** Applies every migration this shard has not recorded. Returns the names applied by this call. */
export function applyMigrations(shard: SqliteD1, migrations: readonly Migration[], nowMs: number): string[] {
  shard.execScript(
    'CREATE TABLE IF NOT EXISTS schema_migrations (name TEXT NOT NULL PRIMARY KEY, applied_at INTEGER NOT NULL)',
  );
  const recorded = shard.raw.prepare('SELECT name FROM schema_migrations').all() as { name: string }[];
  const done = new Set(recorded.map((r) => r.name));
  const applied: string[] = [];
  for (const m of migrations) {
    if (done.has(m.name)) continue;
    try {
      shard.execScript('BEGIN IMMEDIATE');
      shard.execScript(m.sql);
      shard.raw.prepare('INSERT INTO schema_migrations (name, applied_at) VALUES (?, ?)').run(m.name, nowMs);
      shard.execScript('COMMIT');
    } catch {
      try {
        shard.execScript('ROLLBACK');
      } catch {
        // No transaction was open.
      }
      // The SQLite message can echo schema text; the name is enough to act on.
      throw new Error(`migration ${m.name} did not apply; the shard is unchanged`);
    }
    applied.push(m.name);
  }
  return applied;
}
