import type { Principal } from '../auth.js';
import type { Env } from '../env.js';
import { event, HttpError, isObject } from '../http.js';
import { shardFor } from '../shards.js';
import { Enc, fromHex, toHex } from './codec.js';
import { verifyEd25519 } from './ed25519.js';
import { DOMAIN, MAX_CHECKPOINT_BYTES, ZERO_HASH_HEX } from './limits.js';

const DEVICE = /^[0-9a-f]{32}$/;

interface Checkpoint {
  account: string;
  device: string;
  counter: number;
  serverSeq: number;
  chainLink: Uint8Array;
  rosterSeq: number;
  rosterHash: Uint8Array;
  headsDigest: Uint8Array;
  signature: Uint8Array;
}

function bad(reason: string): HttpError {
  return new HttpError(400, 'bad_checkpoint', reason);
}

function refused(status: number, code: string, message: string): HttpError {
  return new HttpError(status, code, message);
}

function uint(raw: Record<string, unknown>, key: string, min = 0): number {
  const v = raw[key];
  if (typeof v !== 'number' || !Number.isSafeInteger(v) || v < min) throw bad(`${key} must be an integer`);
  return v;
}

function hex(raw: Record<string, unknown>, key: string, bytes: number): Uint8Array {
  const v = fromHex(raw[key], bytes);
  if (!v) throw bad(`${key} must be ${bytes} bytes of lower-case hex`);
  return v;
}

/** Shape of a `SignedCheckpoint` as rightkit-vault-sync serialises it (checkpoint.rs). Throws 400. */
function parseCheckpoint(raw: unknown): Checkpoint {
  if (!isObject(raw)) throw bad('checkpoint must be an object');
  if (typeof raw.account !== 'string') throw bad('account must be a string');
  if (typeof raw.device !== 'string' || !DEVICE.test(raw.device)) throw bad('device must be 32 lower-case hex characters');
  return {
    account: raw.account,
    device: raw.device,
    counter: uint(raw, 'counter', 1),
    serverSeq: uint(raw, 'server_seq'),
    chainLink: hex(raw, 'chain_link', 32),
    rosterSeq: uint(raw, 'roster_seq'),
    rosterHash: hex(raw, 'roster_hash', 32),
    headsDigest: hex(raw, 'heads_digest', 32),
    signature: hex(raw, 'signature', 64),
  };
}

function signingBytes(c: Checkpoint): Uint8Array {
  return new Enc(DOMAIN.checkpoint)
    .str(c.account)
    .str(c.device)
    .u64(c.counter)
    .u64(c.serverSeq)
    .bytes(c.chainLink)
    .u64(c.rosterSeq)
    .bytes(c.rosterHash)
    .bytes(c.headsDigest)
    .finish();
}

/** The checkpoint as stored and served: the serde form of `SignedCheckpoint`, fixed key order. */
function canonical(c: Checkpoint): Record<string, unknown> {
  return {
    account: c.account,
    device: c.device,
    counter: c.counter,
    server_seq: c.serverSeq,
    chain_link: toHex(c.chainLink),
    roster_seq: c.rosterSeq,
    roster_hash: toHex(c.rosterHash),
    heads_digest: toHex(c.headsDigest),
    signature: toHex(c.signature),
  };
}

interface DeviceRow {
  revoked_seq: number | null;
  sign_key: string;
  ck_counter: number;
  ck_seq: number;
  ck_body: string | null;
}

export interface CheckpointResult {
  accepted: true;
  counter: number;
  /** The device's rollback floor after this checkpoint: the log position it acknowledged. */
  floor: number;
}

/**
 * POST /v2/sync/checkpoints  { checkpoint }
 *
 * A device's signed statement of where the log stood. The worker accepts it only when it is consistent with
 * what the worker itself holds: the device is in the roster and active, the signature verifies (when the
 * runtime has Ed25519), `server_seq` is within the log and `chain_link` is the stored link there, and
 * `roster_hash` is the stored roster hash at `roster_seq`. The device's counter must rise and its position
 * must not fall (409 `checkpoint_stale`, `checkpoint_fork`, `checkpoint_regression`); the same checkpoint again
 * is accepted without effect. The accepted position is the device's FLOOR: `GET /v2/sync/log` refuses to answer
 * from a log whose head is below any device's floor. The worker cannot read `heads_digest`; clients check it.
 * Cost: 4 prefetch + 1 write statement.
 */
export async function putCheckpoint(env: Env, p: Principal, body: unknown, nowMs: number): Promise<CheckpointResult> {
  if (!isObject(body) || !isObject(body.checkpoint)) throw new HttpError(400, 'bad_request', 'body must be {"checkpoint": {...}}');
  if (JSON.stringify(body.checkpoint).length > MAX_CHECKPOINT_BYTES) throw new HttpError(413, 'body_too_large', 'checkpoint too large');
  const c = parseCheckpoint(body.checkpoint);
  if (c.account !== p.accountId) throw refused(422, 'account_mismatch', 'checkpoint is for another account');

  const db = await shardFor(env, p);
  const [devRes, headRes, linkRes, rosterRes] = await db.batch([
    db
      .prepare(
        `SELECT revoked_seq, sign_key, ck_counter, ck_seq, ck_body FROM v2_devices
         WHERE app = ?1 AND account_id = ?2 AND device = ?3`,
      )
      .bind(p.app, p.accountId, c.device),
    db.prepare('SELECT COALESCE(MAX(seq), 0) AS seq FROM v2_log WHERE app = ?1 AND account_id = ?2').bind(p.app, p.accountId),
    db.prepare('SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3').bind(p.app, p.accountId, c.serverSeq),
    db.prepare('SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3').bind(p.app, p.accountId, c.rosterSeq),
  ]);
  const dev = devRes!.results[0] as DeviceRow | undefined;
  if (!dev) throw refused(422, 'device_unknown', 'device is not in the roster');
  if (dev.revoked_seq !== null) throw refused(422, 'device_revoked', 'device was revoked');

  const verified = await verifyEd25519(fromHex(dev.sign_key, 32)!, signingBytes(c), c.signature);
  if (verified === false) throw refused(422, 'bad_signature', 'checkpoint signature does not verify');

  const headSeq = (headRes!.results[0] as { seq: number }).seq;
  if (c.serverSeq > headSeq) throw refused(409, 'checkpoint_ahead_of_log', `checkpoint is at ${c.serverSeq}, the log head is ${headSeq}`);
  const link = c.serverSeq === 0 ? ZERO_HASH_HEX : (linkRes!.results[0] as { link: string } | undefined)?.link;
  if (link !== toHex(c.chainLink)) throw refused(409, 'checkpoint_chain_mismatch', 'chain_link is not the stored link at server_seq');
  const rosterHash = c.rosterSeq === 0 ? ZERO_HASH_HEX : (rosterRes!.results[0] as { hash: string } | undefined)?.hash;
  if (rosterHash !== toHex(c.rosterHash)) throw refused(409, 'checkpoint_roster_mismatch', 'roster_hash is not the stored hash at roster_seq');

  const sameAsStored = (row: Pick<DeviceRow, 'ck_body'>): boolean =>
    row.ck_body !== null && (JSON.parse(row.ck_body) as { signature?: string }).signature === toHex(c.signature);
  if (c.counter < dev.ck_counter) throw refused(409, 'checkpoint_stale', 'a newer checkpoint of this device is already stored');
  if (c.counter === dev.ck_counter) {
    if (sameAsStored(dev)) return { accepted: true, counter: c.counter, floor: dev.ck_seq };
    throw refused(409, 'checkpoint_fork', 'a different checkpoint holds this counter');
  }
  if (c.serverSeq < dev.ck_seq) throw refused(409, 'checkpoint_regression', 'checkpoint position is below the one already acknowledged');

  const res = await db
    .prepare(
      `UPDATE v2_devices SET ck_counter = ?4, ck_seq = ?5, ck_body = ?6, ck_at = ?7
       WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NULL AND ck_counter < ?4 AND ck_seq <= ?5`,
    )
    .bind(p.app, p.accountId, c.device, c.counter, c.serverSeq, JSON.stringify(canonical(c)), nowMs)
    .run();
  if ((res.meta.changes ?? 0) === 0) {
    // A concurrent checkpoint or a revocation won; the stored state decides.
    const now = await db
      .prepare('SELECT ck_counter, ck_seq, ck_body, revoked_seq, sign_key FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?3')
      .bind(p.app, p.accountId, c.device)
      .first<DeviceRow>();
    if (now && now.revoked_seq === null && now.ck_counter === c.counter && sameAsStored(now)) {
      return { accepted: true, counter: c.counter, floor: now.ck_seq };
    }
    throw refused(409, 'checkpoint_stale', 'a concurrent checkpoint or revocation took precedence');
  }
  event('sync.v2.checkpoint', { app: p.app, verified: verified === true });
  return { accepted: true, counter: c.counter, floor: c.serverSeq };
}

/** GET /v2/sync/checkpoints: the newest accepted checkpoint of each device that has one, plus each floor. */
export async function listCheckpoints(
  env: Env,
  p: Principal,
): Promise<{ checkpoints: unknown[]; floors: Record<string, number> }> {
  const db = await shardFor(env, p);
  const res = await db
    .prepare(
      `SELECT device, ck_seq, ck_body FROM v2_devices
       WHERE app = ?1 AND account_id = ?2 AND ck_counter > 0 AND ck_body IS NOT NULL ORDER BY device`,
    )
    .bind(p.app, p.accountId)
    .all<{ device: string; ck_seq: number; ck_body: string }>();
  const floors: Record<string, number> = {};
  for (const r of res.results) floors[r.device] = r.ck_seq;
  return { checkpoints: res.results.map((r) => JSON.parse(r.ck_body) as unknown), floors };
}
