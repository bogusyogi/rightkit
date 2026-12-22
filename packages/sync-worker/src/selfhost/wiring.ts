import { mkdir } from 'node:fs/promises';
import type { Env } from '../env.js';
import { DirBlobStore } from './blob-dir.js';
import { passthroughEnv, type SourceEnv } from './config.js';
import { applyMigrations, readMigrations } from './migrate.js';
import { SqliteD1 } from './sqlite-d1.js';

/** An opened self-hosted store: the Worker `Env` and the means to close the database files. */
export interface Store {
  readonly env: Env;
  close(): void;
}

export interface OpenOptions {
  source: SourceEnv;
  dataDir: string;
  migrationsDir: string;
  shardCount: number;
  nowMs: number;
}

/**
 * Opens one SQLite file per shard (`shard-<n>.sqlite`, bound as DB_<n>), applies the migrations to each, opens the blob
 * directory (`blobs/`, bound as BLOBS) and returns the Worker `Env`. Worker settings come from `source` by name.
 */
export async function openStore(opts: OpenOptions): Promise<Store> {
  await mkdir(opts.dataDir, { recursive: true });
  const shards: SqliteD1[] = [];
  try {
    for (let i = 0; i < opts.shardCount; i++) shards.push(new SqliteD1(`${opts.dataDir}/shard-${i}.sqlite`));
    const migrations = await readMigrations(opts.migrationsDir);
    for (const shard of shards) applyMigrations(shard, migrations, opts.nowMs);
    const blobs = await DirBlobStore.open(`${opts.dataDir}/blobs`);

    const values: Record<string, unknown> = { ...passthroughEnv(opts.source), SHARD_COUNT: String(opts.shardCount) };
    shards.forEach((shard, i) => {
      values[`DB_${i}`] = shard.asD1();
    });
    values.BLOBS = blobs;
    return {
      env: values as unknown as Env,
      close: () => {
        for (const shard of shards) shard.close();
      },
    };
  } catch (e) {
    for (const shard of shards) {
      try {
        shard.close();
      } catch {
        // Already closed.
      }
    }
    throw e;
  }
}
