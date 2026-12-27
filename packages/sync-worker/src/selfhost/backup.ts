import { mkdir, readFile, rename, writeFile } from 'node:fs/promises';
import { decodeBase64, encodeBase64, sha256Hex, toArrayBuffer, toBytes } from '../base64.js';
import type { DeploymentMode } from '../env.js';
import { chainLink, fromHex, toHex } from '../v2/codec.js';
import { ZERO_HASH_HEX } from '../v2/limits.js';
import { DirBlobStore } from './blob-dir.js';
import { applyMigrations, readMigrations } from './migrate.js';
import { SqliteD1, type SqlValue } from './sqlite-d1.js';

/**
 * Portable ciphertext backup/export and verified restore (`rightkit-sync-backup/1`).
 *
 * Exports only durable ciphertext and signed protocol metadata (never ephemeral throttles, pairing slots,
 * or Worker secrets). Every table file and every sealed blob is SHA-256 verified before restore, and the
 * `v2_log` hash chain and `v2_devices` checkpoint floors are verified so a truncated or tampered archive
 * is refused before touching the target database.
 */

export const BACKUP_FORMAT = 'rightkit-sync-backup/1' as const;

export interface TableSpec {
  readonly name: string;
  readonly columns: readonly string[];
  readonly orderBy: string;
  readonly blobColumns: readonly string[];
}

export const BACKUP_TABLES: readonly TableSpec[] = [
  {
    name: 'v2_deployment_owner',
    columns: ['singleton', 'app', 'account_id', 'root_device', 'claimed_at'],
    orderBy: 'singleton ASC',
    blobColumns: [],
  },
  {
    name: 'v2_roster',
    columns: ['app', 'account_id', 'seq', 'hash', 'prev_hash', 'action', 'device', 'signer', 'log_seq', 'entry', 'created_at'],
    orderBy: 'app ASC, account_id ASC, seq ASC',
    blobColumns: [],
  },
  {
    name: 'v2_devices',
    columns: ['app', 'account_id', 'device', 'sign_key', 'enrolled_seq', 'revoked_seq', 'revoked_at', 'ck_counter', 'ck_seq', 'ck_body', 'ck_at'],
    orderBy: 'app ASC, account_id ASC, device ASC',
    blobColumns: [],
  },
  {
    name: 'v2_log',
    columns: ['app', 'account_id', 'seq', 'op_id', 'link', 'prev_link', 'device', 'size_bytes', 'bytes_cum', 'op', 'ciphertext', 'created_at'],
    orderBy: 'app ASC, account_id ASC, seq ASC',
    blobColumns: ['ciphertext'],
  },
  {
    name: 'v2_recovery',
    columns: ['app', 'account_id', 'verifier', 'generation', 'state', 'claimed_at', 'meta', 'statements', 'webauthn', 'updated_at'],
    orderBy: 'app ASC, account_id ASC',
    blobColumns: [],
  },
  {
    name: 'zones',
    columns: ['app', 'account_id', 'zone', 'last_seq', 'created_at', 'floor_seq'],
    orderBy: 'app ASC, account_id ASC, zone ASC',
    blobColumns: [],
  },
  {
    name: 'records',
    columns: ['app', 'account_id', 'zone', 'name', 'type', 'seq', 'version', 'updated_at', 'deleted_at', 'enc', 'r2_key', 'size_bytes', 'created_at', 'compacted_at'],
    orderBy: 'app ASC, account_id ASC, zone ASC, name ASC',
    blobColumns: ['enc'],
  },
  {
    name: 'erased_accounts',
    columns: ['app', 'account_id', 'erased_at'],
    orderBy: 'app ASC, account_id ASC',
    blobColumns: [],
  },
] as const;

export const ALL_STATE_TABLES: readonly string[] = [
  'v2_deployment_owner',
  'v2_roster',
  'v2_devices',
  'v2_log',
  'v2_recovery',
  'v2_pair_slots',
  'v2_pair_messages',
  'v2_recovery_tokens',
  'v2_throttle',
  'zones',
  'records',
  'rate_limits',
  'erased_accounts',
] as const;

export interface BackupTableEntry {
  rows: number;
  file: string;
  sha256: string;
}

export interface BackupBlobEntry {
  key: string;
  size: number;
  sha256: string;
  file: string;
}

export interface BackupManifest {
  format: typeof BACKUP_FORMAT;
  created_at: string;
  worker_version: string;
  deployment_mode: DeploymentMode;
  tables: Record<string, BackupTableEntry>;
  blobs: BackupBlobEntry[];
}

export interface VerifiedBackup {
  manifest: BackupManifest;
  tables: Record<string, Record<string, SqlValue>[]>;
  blobs: { key: string; bytes: Uint8Array; sha256: string; file: string }[];
}

export class BackupVerificationError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'BackupVerificationError';
  }
}

export class BackupRestoreError extends Error {
  constructor(message: string) {
    super(message);
    this.name = 'BackupRestoreError';
  }
}

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: false });

function encodeRow(spec: TableSpec, row: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const col of spec.columns) {
    const val = row[col];
    if (val === undefined || val === null) {
      out[col] = null;
      continue;
    }
    if (spec.blobColumns.includes(col)) {
      const bytes = toBytes(val);
      if (bytes === null) {
        throw new BackupVerificationError(`table ${spec.name} column ${col} is not binary`);
      }
      out[col] = { __rk_b64: encodeBase64(bytes) };
    } else if (typeof val === 'bigint') {
      out[col] = Number(val);
    } else {
      out[col] = val;
    }
  }
  return out;
}

function decodeRow(spec: TableSpec, raw: unknown): Record<string, SqlValue> {
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) {
    throw new BackupVerificationError(`table ${spec.name} contains a non-object row`);
  }
  const obj = raw as Record<string, unknown>;
  const out: Record<string, SqlValue> = {};
  for (const col of spec.columns) {
    const val = obj[col];
    if (val === undefined || val === null) {
      out[col] = null;
      continue;
    }
    if (spec.blobColumns.includes(col)) {
      if (typeof val !== 'object' || val === null || Array.isArray(val) || typeof (val as Record<string, unknown>).__rk_b64 !== 'string') {
        throw new BackupVerificationError(`table ${spec.name} column ${col} must be a base64 wrapper or null`);
      }
      const bytes = decodeBase64((val as { __rk_b64: string }).__rk_b64);
      if (!bytes) {
        throw new BackupVerificationError(`table ${spec.name} column ${col} contains invalid base64`);
      }
      out[col] = bytes;
    } else if (typeof val === 'string' || typeof val === 'number') {
      out[col] = val;
    } else {
      throw new BackupVerificationError(`table ${spec.name} column ${col} has unsupported value type`);
    }
  }
  return out;
}

/** Verify v2_log gap-free sequences, hash chain links, and v2_devices checkpoint floors. */
export async function verifyLogAndFloors(
  tables: Record<string, Record<string, SqlValue>[]>,
): Promise<void> {
  const logRows = tables.v2_log ?? [];
  const deviceRows = tables.v2_devices ?? [];

  const byAccount = new Map<string, Record<string, SqlValue>[]>();
  for (const row of logRows) {
    const k = `${String(row.app)}|${String(row.account_id)}`;
    const list = byAccount.get(k) ?? [];
    list.push(row);
    byAccount.set(k, list);
  }

  const headByAccount = new Map<string, number>();
  for (const [acct, rows] of byAccount.entries()) {
    rows.sort((a, b) => Number(a.seq) - Number(b.seq));
    let prevLink = ZERO_HASH_HEX;
    for (let i = 0; i < rows.length; i++) {
      const row = rows[i]!;
      const expectedSeq = i + 1;
      if (Number(row.seq) !== expectedSeq) {
        throw new BackupVerificationError(`v2_log gap or duplicate at seq ${String(row.seq)} (expected ${expectedSeq})`);
      }
      if (String(row.prev_link) !== prevLink) {
        throw new BackupVerificationError(`v2_log prev_link mismatch at seq ${expectedSeq}`);
      }
      const prevBytes = fromHex(prevLink, 32);
      const opIdBytes = fromHex(String(row.op_id), 32);
      if (!prevBytes || !opIdBytes) {
        throw new BackupVerificationError(`v2_log invalid hex hash at seq ${expectedSeq}`);
      }
      const expectedLink = toHex(await chainLink(prevBytes, expectedSeq, opIdBytes));
      if (String(row.link) !== expectedLink) {
        throw new BackupVerificationError(`v2_log chain link mismatch at seq ${expectedSeq}`);
      }
      prevLink = expectedLink;
    }
    headByAccount.set(acct, rows.length);
  }

  for (const dev of deviceRows) {
    const acct = `${String(dev.app)}|${String(dev.account_id)}`;
    const floor = Number(dev.ck_seq ?? 0);
    const head = headByAccount.get(acct) ?? 0;
    if (head < floor) {
      throw new BackupVerificationError(
        `backup log head ${head} is behind acknowledged checkpoint floor ${floor}`,
      );
    }
  }
}

export interface WriteArchiveOptions {
  outDir: string;
  tables: Record<string, Record<string, unknown>[]>;
  blobs: { key: string; bytes: Uint8Array }[];
  deploymentMode?: DeploymentMode;
  workerVersion?: string;
  nowIso?: string;
}

/** Write a verified `rightkit-sync-backup/1` archive directory from table rows and sealed blobs. */
export async function writeBackupArchive(opts: WriteArchiveOptions): Promise<BackupManifest> {
  await mkdir(`${opts.outDir}/tables`, { recursive: true });
  await mkdir(`${opts.outDir}/blobs`, { recursive: true });

  const tableEntries: Record<string, BackupTableEntry> = {};
  const decodedForCheck: Record<string, Record<string, SqlValue>[]> = {};

  for (const spec of BACKUP_TABLES) {
    const rawRows = opts.tables[spec.name] ?? [];
    const encodedRows = rawRows.map((r) => encodeRow(spec, r));
    decodedForCheck[spec.name] = encodedRows.map((r) => decodeRow(spec, r));
    const jsonBytes = encoder.encode(`${JSON.stringify(encodedRows, null, 2)}\n`);
    const digest = await sha256Hex(jsonBytes);
    const relFile = `tables/${spec.name}.json`;
    await writeFile(`${opts.outDir}/${relFile}`, jsonBytes);
    tableEntries[spec.name] = { rows: encodedRows.length, file: relFile, sha256: digest };
  }

  await verifyLogAndFloors(decodedForCheck);

  const sortedBlobs = [...opts.blobs].sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
  const blobEntries: BackupBlobEntry[] = [];
  for (const blob of sortedBlobs) {
    const digest = await sha256Hex(blob.bytes);
    const relFile = `blobs/${digest}.bin`;
    await writeFile(`${opts.outDir}/${relFile}`, blob.bytes);
    blobEntries.push({
      key: blob.key,
      size: blob.bytes.byteLength,
      sha256: digest,
      file: relFile,
    });
  }

  const manifest: BackupManifest = {
    format: BACKUP_FORMAT,
    created_at: opts.nowIso ?? new Date().toISOString(),
    worker_version: opts.workerVersion ?? '0.3.0',
    deployment_mode: opts.deploymentMode ?? 'single-owner',
    tables: tableEntries,
    blobs: blobEntries,
  };
  const tmpManifest = `${opts.outDir}/manifest.json.tmp`;
  await writeFile(tmpManifest, encoder.encode(`${JSON.stringify(manifest, null, 2)}\n`));
  await rename(tmpManifest, `${opts.outDir}/manifest.json`);
  return manifest;
}

export interface ExportSelfhostOptions {
  dataDir: string;
  outDir: string;
  shardCount?: number;
  deploymentMode?: DeploymentMode;
  workerVersion?: string;
}

/** Export a local self-hosted deployment (`shard-*.sqlite` + `blobs/`) into a verified backup archive. */
export async function exportSelfhostBackup(opts: ExportSelfhostOptions): Promise<BackupManifest> {
  const shardCount = opts.shardCount ?? 1;
  const tables: Record<string, Record<string, unknown>[]> = {};
  for (const spec of BACKUP_TABLES) tables[spec.name] = [];

  for (let i = 0; i < shardCount; i++) {
    const db = new SqliteD1(`${opts.dataDir}/shard-${i}.sqlite`);
    try {
      for (const spec of BACKUP_TABLES) {
        const rows = db.raw
          .prepare(`SELECT ${spec.columns.join(', ')} FROM ${spec.name} ORDER BY ${spec.orderBy}`)
          .all();
        tables[spec.name]!.push(...rows);
      }
    } finally {
      db.close();
    }
  }

  const blobStore = await DirBlobStore.open(`${opts.dataDir}/blobs`);
  const blobs: { key: string; bytes: Uint8Array }[] = [];
  let cursor: string | undefined;
  for (;;) {
    const page = await blobStore.list({ prefix: '', limit: 1000, cursor });
    for (const item of page.objects) {
      const obj = await blobStore.get(item.key);
      if (obj) {
        blobs.push({ key: item.key, bytes: new Uint8Array(await obj.arrayBuffer()) });
      }
    }
    if (!page.truncated) break;
    cursor = page.cursor;
  }

  return writeBackupArchive({
    outDir: opts.outDir,
    tables,
    blobs,
    deploymentMode: opts.deploymentMode ?? 'single-owner',
    workerVersion: opts.workerVersion ?? '0.3.0',
  });
}

function assertSafeRelativePath(rel: string, prefix: string): void {
  if (!rel.startsWith(prefix) || rel.includes('..') || rel.includes('\\')) {
    throw new BackupVerificationError(`invalid archive path: ${rel}`);
  }
}

/** Verify a `rightkit-sync-backup/1` directory: manifest, table SHA-256s, blob SHA-256s, log chain & floors. */
export async function verifyBackup(backupDir: string): Promise<VerifiedBackup> {
  let manifestRaw: unknown;
  try {
    manifestRaw = JSON.parse(decoder.decode(await readFile(`${backupDir}/manifest.json`)));
  } catch {
    throw new BackupVerificationError('missing or unreadable manifest.json');
  }
  if (typeof manifestRaw !== 'object' || manifestRaw === null || Array.isArray(manifestRaw)) {
    throw new BackupVerificationError('manifest must be a JSON object');
  }
  const manifest = manifestRaw as BackupManifest;
  if (manifest.format !== BACKUP_FORMAT) {
    throw new BackupVerificationError(`unsupported backup format: ${String(manifest.format)}`);
  }
  if (typeof manifest.tables !== 'object' || manifest.tables === null || !Array.isArray(manifest.blobs)) {
    throw new BackupVerificationError('manifest missing tables or blobs');
  }

  const tables: Record<string, Record<string, SqlValue>[]> = {};
  for (const spec of BACKUP_TABLES) {
    const entry = manifest.tables[spec.name];
    if (!entry || typeof entry.file !== 'string' || typeof entry.sha256 !== 'string' || typeof entry.rows !== 'number') {
      throw new BackupVerificationError(`manifest missing table entry for ${spec.name}`);
    }
    assertSafeRelativePath(entry.file, 'tables/');
    const bytes = await readFile(`${backupDir}/${entry.file}`);
    const actualHash = await sha256Hex(bytes);
    if (actualHash !== entry.sha256) {
      throw new BackupVerificationError(`checksum mismatch for ${spec.name}`);
    }
    const parsed = JSON.parse(decoder.decode(bytes)) as unknown;
    if (!Array.isArray(parsed) || parsed.length !== entry.rows) {
      throw new BackupVerificationError(`row count mismatch for ${spec.name}`);
    }
    tables[spec.name] = parsed.map((row) => decodeRow(spec, row));
  }

  await verifyLogAndFloors(tables);

  const blobs: { key: string; bytes: Uint8Array; sha256: string; file: string }[] = [];
  for (const entry of manifest.blobs) {
    if (typeof entry.key !== 'string' || typeof entry.file !== 'string' || typeof entry.sha256 !== 'string' || typeof entry.size !== 'number') {
      throw new BackupVerificationError('malformed blob entry in manifest');
    }
    assertSafeRelativePath(entry.file, 'blobs/');
    const bytes = await readFile(`${backupDir}/${entry.file}`);
    if (bytes.byteLength !== entry.size) {
      throw new BackupVerificationError(`size mismatch for blob ${entry.key}`);
    }
    const actualHash = await sha256Hex(bytes);
    if (actualHash !== entry.sha256) {
      throw new BackupVerificationError(`checksum mismatch for blob ${entry.key}`);
    }
    blobs.push({ key: entry.key, bytes, sha256: actualHash, file: entry.file });
  }

  return { manifest, tables, blobs };
}

export interface RestoreSelfhostOptions {
  backupDir: string;
  dataDir: string;
  migrationsDir: string;
  nowMs?: number;
}

/**
 * Restore a verified `rightkit-sync-backup/1` archive into a fresh single-shard self-hosted deployment.
 * Verifies every checksum and log chain BEFORE touching the target directory, and refuses a non-empty target.
 */
export async function restoreSelfhostBackup(opts: RestoreSelfhostOptions): Promise<BackupManifest> {
  const verified = await verifyBackup(opts.backupDir);
  await mkdir(opts.dataDir, { recursive: true });
  const db = new SqliteD1(`${opts.dataDir}/shard-0.sqlite`);
  try {
    const migrations = await readMigrations(opts.migrationsDir);
    applyMigrations(db, migrations, opts.nowMs ?? Date.now());

    // Refuse to overwrite an existing deployment that already holds any state in any table.
    for (const tableName of ALL_STATE_TABLES) {
      const existing = db.raw.prepare(`SELECT COUNT(*) AS n FROM ${tableName}`).all()[0] as { n: number };
      if (Number(existing.n) > 0) {
        throw new BackupRestoreError(`target database is not empty (${tableName} already has ${existing.n} rows)`);
      }
    }

    db.execScript('BEGIN IMMEDIATE');
    try {
      for (const spec of BACKUP_TABLES) {
        const rows = verified.tables[spec.name] ?? [];
        if (rows.length === 0) continue;
        const placeholders = spec.columns.map((_, idx) => `?${idx + 1}`).join(', ');
        const stmt = db.raw.prepare(`INSERT INTO ${spec.name} (${spec.columns.join(', ')}) VALUES (${placeholders})`);
        for (const row of rows) {
          const vals = spec.columns.map((c) => row[c] ?? null);
          stmt.run(...vals);
        }
      }
      db.execScript('COMMIT');
    } catch (e) {
      try {
        db.execScript('ROLLBACK');
      } catch {
        // Already rolled back.
      }
      throw e;
    }
  } finally {
    db.close();
  }

  const blobStore = await DirBlobStore.open(`${opts.dataDir}/blobs`);
  for (const blob of verified.blobs) {
    await blobStore.put(blob.key, toArrayBuffer(blob.bytes), { sha256: blob.sha256 });
  }

  return verified.manifest;
}

function sqlLiteral(v: SqlValue): string {
  if (v === null) return 'NULL';
  if (typeof v === 'number' || typeof v === 'bigint') return String(v);
  if (v instanceof Uint8Array) return `X'${toHex(v)}'`;
  return `'${v.replace(/'/g, "''")}'`;
}

/**
 * Generate a deterministic SQL script from a verified backup archive for restoring into a fresh Cloudflare D1 database.
 * Note: Cloudflare D1 executes SQL files cleanly without explicit BEGIN/COMMIT statements when run via `wrangler d1 execute --file`.
 */
export async function generateRestoreSql(backupDir: string): Promise<{ sql: string; manifest: BackupManifest }> {
  const verified = await verifyBackup(backupDir);
  const lines: string[] = [
    `-- rightkit-sync-backup/1 restore script`,
    `-- created_at: ${verified.manifest.created_at}`,
  ];
  for (const spec of BACKUP_TABLES) {
    const rows = verified.tables[spec.name] ?? [];
    for (const row of rows) {
      const vals = spec.columns.map((c) => sqlLiteral(row[c] ?? null)).join(', ');
      lines.push(`INSERT INTO ${spec.name} (${spec.columns.join(', ')}) VALUES (${vals});`);
    }
  }
  return { sql: `${lines.join('\n')}\n`, manifest: verified.manifest };
}
