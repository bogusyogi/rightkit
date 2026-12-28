/**
 * Portable ciphertext backup/export and verified restore (`rightkit-sync-backup/1`)
 * for `rightkit-vault-sync-worker` Cloudflare D1 + R2 deployments.
 *
 * Pure Node ESM (`node:crypto` + `node:fs` only; zero TypeScript build step, zero `node:sqlite`).
 *
 * Exports only durable ciphertext and signed protocol metadata (never ephemeral throttles,
 * pairing slots, or Worker secrets). Every table file and every sealed blob is SHA-256
 * verified before restore, and the `v2_log` hash chain and `v2_devices` checkpoint floors
 * are verified so a truncated or tampered archive is refused before touching the target D1 database.
 */

import { createHash } from 'node:crypto';
import { chmod, mkdir, readFile, rename, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

export const BACKUP_FORMAT = 'rightkit-sync-backup/1';
const CHAIN_DOMAIN = 'rightkit-vault-sync/chain/1';
const ZERO_HASH_HEX = '00'.repeat(32);
const HEX_RE = /^(?:[0-9a-f]{2})*$/;
const B64_RE = /^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/;

export const BACKUP_TABLES = Object.freeze([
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
]);

// Durable/session state tables checked for emptiness before restore or --database-id deploy.
// Intentionally excludes v2_throttle and rate_limits because unauthenticated requests to a fresh
// deployment write throttle rows and must never block a legitimate restore.
export const ALL_STATE_TABLES = Object.freeze([
  'v2_deployment_owner',
  'v2_roster',
  'v2_devices',
  'v2_log',
  'v2_recovery',
  'v2_pair_slots',
  'v2_pair_messages',
  'v2_recovery_tokens',
  'zones',
  'records',
  'erased_accounts',
]);

export class BackupVerificationError extends Error {
  constructor(message) {
    super(message);
    this.name = 'BackupVerificationError';
  }
}

const encoder = new TextEncoder();
const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: false });

export function sha256Hex(bytes) {
  return createHash('sha256').update(bytes).digest('hex');
}

export function toHex(bytes) {
  return Buffer.from(bytes).toString('hex');
}

export function fromHex(text, expectedBytes) {
  if (typeof text !== 'string' || !HEX_RE.test(text)) return null;
  if (expectedBytes !== undefined && text.length !== expectedBytes * 2) return null;
  return new Uint8Array(Buffer.from(text, 'hex'));
}

function encodeU64BE(v) {
  if (!Number.isSafeInteger(v) || v < 0) throw new RangeError('u64 out of range');
  const b = new Uint8Array(8);
  new DataView(b.buffer).setBigUint64(0, BigInt(v));
  return b;
}

/** Chain link matching `rightkit-vault-sync` `codec.rs` (`Enc` + SHA-256). */
export function chainLinkHex(prevBytes, seq, opIdBytes) {
  const domain = encoder.encode(CHAIN_DOMAIN);
  const hash = createHash('sha256');
  hash.update(encodeU64BE(domain.byteLength));
  hash.update(domain);
  hash.update(encodeU64BE(prevBytes.byteLength));
  hash.update(prevBytes);
  hash.update(encodeU64BE(seq));
  hash.update(encodeU64BE(opIdBytes.byteLength));
  hash.update(opIdBytes);
  return hash.digest('hex');
}

function toBytes(val) {
  if (val instanceof Uint8Array) return val;
  if (ArrayBuffer.isView(val)) return new Uint8Array(val.buffer, val.byteOffset, val.byteLength);
  if (val instanceof ArrayBuffer) return new Uint8Array(val);
  if (Array.isArray(val) && val.every((n) => Number.isInteger(n) && n >= 0 && n <= 255)) {
    return Uint8Array.from(val);
  }
  return null;
}

function decodeStrictBase64(text) {
  if (typeof text !== 'string' || text.length % 4 !== 0 || !B64_RE.test(text)) return null;
  return new Uint8Array(Buffer.from(text, 'base64'));
}

function encodeRow(spec, row) {
  const out = {};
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
      out[col] = { __rk_b64: Buffer.from(bytes).toString('base64') };
    } else if (typeof val === 'bigint') {
      out[col] = Number(val);
    } else {
      out[col] = val;
    }
  }
  return out;
}

function decodeRow(spec, raw) {
  if (typeof raw !== 'object' || raw === null || Array.isArray(raw)) {
    throw new BackupVerificationError(`table ${spec.name} contains a non-object row`);
  }
  const out = {};
  for (const col of spec.columns) {
    const val = raw[col];
    if (val === undefined || val === null) {
      out[col] = null;
      continue;
    }
    if (spec.blobColumns.includes(col)) {
      if (typeof val !== 'object' || val === null || Array.isArray(val) || typeof val.__rk_b64 !== 'string') {
        throw new BackupVerificationError(`table ${spec.name} column ${col} must be a base64 wrapper or null`);
      }
      const bytes = decodeStrictBase64(val.__rk_b64);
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

/** Verify `v2_log` gap-free sequences, hash chain links, and `v2_devices` checkpoint floors. */
export async function verifyLogAndFloors(tables) {
  const logRows = tables.v2_log ?? [];
  const deviceRows = tables.v2_devices ?? [];

  const byAccount = new Map();
  for (const row of logRows) {
    const k = `${String(row.app)}|${String(row.account_id)}`;
    const list = byAccount.get(k) ?? [];
    list.push(row);
    byAccount.set(k, list);
  }

  const headByAccount = new Map();
  for (const [acct, rows] of byAccount.entries()) {
    rows.sort((a, b) => Number(a.seq) - Number(b.seq));
    let prevLink = ZERO_HASH_HEX;
    for (let i = 0; i < rows.length; i++) {
      const row = rows[i];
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
      const expectedLink = chainLinkHex(prevBytes, expectedSeq, opIdBytes);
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

async function ensurePrivateDir(dirPath) {
  await mkdir(dirPath, { recursive: true, mode: 0o700 });
  if (process.platform !== 'win32') {
    await chmod(dirPath, 0o700);
  }
}

async function writePrivateFile(filePath, data) {
  await writeFile(filePath, data, { mode: 0o600 });
  if (process.platform !== 'win32') {
    await chmod(filePath, 0o600);
  }
}

/** Write a verified `rightkit-sync-backup/1` archive directory from table rows and sealed blobs. */
export async function writeBackupArchive(opts) {
  await ensurePrivateDir(opts.outDir);
  await ensurePrivateDir(join(opts.outDir, 'tables'));
  await ensurePrivateDir(join(opts.outDir, 'blobs'));

  const tableEntries = {};
  const decodedForCheck = {};

  for (const spec of BACKUP_TABLES) {
    const rawRows = opts.tables[spec.name] ?? [];
    const encodedRows = rawRows.map((r) => encodeRow(spec, r));
    decodedForCheck[spec.name] = encodedRows.map((r) => decodeRow(spec, r));
    const jsonBytes = encoder.encode(`${JSON.stringify(encodedRows, null, 2)}\n`);
    const digest = sha256Hex(jsonBytes);
    const relFile = `tables/${spec.name}.json`;
    await writePrivateFile(join(opts.outDir, relFile), jsonBytes);
    tableEntries[spec.name] = { rows: encodedRows.length, file: relFile, sha256: digest };
  }

  await verifyLogAndFloors(decodedForCheck);

  const sortedBlobs = [...opts.blobs].sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
  const blobEntries = [];
  for (const blob of sortedBlobs) {
    const digest = sha256Hex(blob.bytes);
    const relFile = `blobs/${digest}.bin`;
    await writePrivateFile(join(opts.outDir, relFile), blob.bytes);
    blobEntries.push({
      key: blob.key,
      size: blob.bytes.byteLength,
      sha256: digest,
      file: relFile,
    });
  }

  const manifest = {
    format: BACKUP_FORMAT,
    created_at: opts.nowIso ?? new Date().toISOString(),
    worker_version: opts.workerVersion ?? '0.1.0',
    deployment_mode: opts.deploymentMode ?? 'single-owner',
    tables: tableEntries,
    blobs: blobEntries,
  };
  const tmpManifest = join(opts.outDir, 'manifest.json.tmp');
  await writePrivateFile(tmpManifest, encoder.encode(`${JSON.stringify(manifest, null, 2)}\n`));
  const manifestPath = join(opts.outDir, 'manifest.json');
  await rename(tmpManifest, manifestPath);
  if (process.platform !== 'win32') {
    await chmod(manifestPath, 0o600);
  }
  return manifest;
}

function assertSafeRelativePath(rel, prefix) {
  if (!rel.startsWith(prefix) || rel.includes('..') || rel.includes('\\')) {
    throw new BackupVerificationError(`invalid archive path: ${rel}`);
  }
}

/** Verify a `rightkit-sync-backup/1` directory: manifest, table SHA-256s, blob SHA-256s, log chain & floors. */
export async function verifyBackup(backupDir) {
  let manifest;
  try {
    manifest = JSON.parse(decoder.decode(await readFile(join(backupDir, 'manifest.json'))));
  } catch {
    throw new BackupVerificationError('missing or unreadable manifest.json');
  }
  if (typeof manifest !== 'object' || manifest === null || Array.isArray(manifest)) {
    throw new BackupVerificationError('manifest must be a JSON object');
  }
  if (manifest.format !== BACKUP_FORMAT) {
    throw new BackupVerificationError(`unsupported backup format: ${String(manifest.format)}`);
  }
  if (typeof manifest.tables !== 'object' || manifest.tables === null || !Array.isArray(manifest.blobs)) {
    throw new BackupVerificationError('manifest missing tables or blobs');
  }

  const tables = {};
  for (const spec of BACKUP_TABLES) {
    const entry = manifest.tables[spec.name];
    if (!entry || typeof entry.file !== 'string' || typeof entry.sha256 !== 'string' || typeof entry.rows !== 'number') {
      throw new BackupVerificationError(`manifest missing table entry for ${spec.name}`);
    }
    assertSafeRelativePath(entry.file, 'tables/');
    const bytes = await readFile(join(backupDir, entry.file));
    const actualHash = sha256Hex(bytes);
    if (actualHash !== entry.sha256) {
      throw new BackupVerificationError(`checksum mismatch for ${spec.name}`);
    }
    const parsed = JSON.parse(decoder.decode(bytes));
    if (!Array.isArray(parsed) || parsed.length !== entry.rows) {
      throw new BackupVerificationError(`row count mismatch for ${spec.name}`);
    }
    tables[spec.name] = parsed.map((row) => decodeRow(spec, row));
  }

  await verifyLogAndFloors(tables);

  const blobs = [];
  for (const entry of manifest.blobs) {
    if (typeof entry.key !== 'string' || typeof entry.file !== 'string' || typeof entry.sha256 !== 'string' || typeof entry.size !== 'number') {
      throw new BackupVerificationError('malformed blob entry in manifest');
    }
    assertSafeRelativePath(entry.file, 'blobs/');
    const bytes = await readFile(join(backupDir, entry.file));
    if (bytes.byteLength !== entry.size) {
      throw new BackupVerificationError(`size mismatch for blob ${entry.key}`);
    }
    const actualHash = sha256Hex(bytes);
    if (actualHash !== entry.sha256) {
      throw new BackupVerificationError(`checksum mismatch for blob ${entry.key}`);
    }
    blobs.push({
      key: entry.key,
      bytes: new Uint8Array(bytes.buffer, bytes.byteOffset, bytes.byteLength),
      sha256: actualHash,
      file: entry.file,
    });
  }

  return { manifest, tables, blobs };
}

function sqlLiteral(v) {
  if (v === null) return 'NULL';
  if (typeof v === 'number' || typeof v === 'bigint') return String(v);
  if (v instanceof Uint8Array) return `X'${toHex(v)}'`;
  return `'${String(v).replace(/'/g, "''")}'`;
}

/**
 * Generate a deterministic SQL script from a verified backup archive for restoring into a fresh
 * Cloudflare D1 database (no explicit BEGIN/COMMIT, as required by `wrangler d1 execute --file`).
 */
export async function generateRestoreSql(backupDir) {
  const verified = await verifyBackup(backupDir);
  const lines = [
    '-- rightkit-sync-backup/1 restore script',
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
