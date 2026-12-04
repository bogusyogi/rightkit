import { toArrayBuffer, toBytes } from '../base64.js';
import { config, MAX_CHANGES_LIMIT, PAGE_BYTE_BUDGET, type Env } from '../env.js';
import { event, HttpError, isObject } from '../http.js';
import { shardFor } from '../shards.js';
import type { Principal } from '../auth.js';
import { chainLink, Enc, equalBytes, fromHex, sha256, toHex } from './codec.js';
import { verifyEd25519 } from './ed25519.js';
import { DOMAIN, MAX_LOG_PAGE, MAX_OP_CIPHERTEXT_BYTES, MAX_OP_PARENTS, MAX_PUSH_CIPHERTEXT_BYTES, ZERO_HASH_HEX } from './limits.js';

const NAME = /^[A-Za-z0-9._:@-]{1,128}$/;
const DEVICE = /^[0-9a-f]{32}$/;
const ZERO_HASH = new Uint8Array(32);

/** A `SignedOp` of rightkit-vault-sync (ops.rs), with the ciphertext decoded. */
interface ParsedOp {
  /** Everything except the ciphertext, in the serde form, as it is stored. */
  meta: Record<string, unknown>;
  account: string;
  device: string;
  counter: number;
  kind: 'put' | 'delete';
  ciphertext: Uint8Array;
  signature: Uint8Array;
  signingBytes: Uint8Array;
  claimedId: string;
}

class OpRefused extends Error {
  constructor(
    readonly code: string,
    message: string,
    readonly permanent: boolean,
  ) {
    super(message);
  }
}

function invalid(message: string): OpRefused {
  return new OpRefused('invalid_op', message, true);
}

function name(v: unknown, what: string): string {
  if (typeof v !== 'string' || !NAME.test(v)) throw invalid(`${what} must match [A-Za-z0-9._:@-]{1,128}`);
  return v;
}

function uint(raw: Record<string, unknown>, key: string): number {
  const v = raw[key];
  if (typeof v !== 'number' || !Number.isSafeInteger(v) || v < 0) throw invalid(`${key} must be an integer`);
  return v;
}

/** Shape and canonical bytes of one operation. It needs no roster and no key. Throws `OpRefused`. */
async function parseOp(raw: unknown): Promise<ParsedOp> {
  if (!isObject(raw)) throw invalid('op must be an object');
  const account = name(raw.account, 'account');
  const device = raw.device;
  if (typeof device !== 'string' || !DEVICE.test(device)) throw invalid('device must be 32 lower-case hex characters');
  const collection = name(raw.collection, 'collection');
  const item = name(raw.item, 'item');
  if (typeof raw.revision !== 'string' || !/^[0-9a-f]{32}$/.test(raw.revision)) throw invalid('revision must be 32 hex characters');
  const counter = uint(raw, 'counter');
  if (counter === 0) throw invalid('counter starts at 1');
  if (!Array.isArray(raw.parents) || raw.parents.length > MAX_OP_PARENTS) throw invalid('too many parents');
  const parents: string[] = [];
  for (const parent of raw.parents) {
    const p = name(parent, 'parent');
    if (parents.length > 0 && parents[parents.length - 1]! >= p) throw invalid('parents must be sorted and unique');
    parents.push(p);
  }
  const kind = raw.kind;
  if (kind !== 'put' && kind !== 'delete') throw invalid('kind must be "put" or "delete"');
  const keyEpoch = uint(raw, 'key_epoch');
  const rosterSeq = uint(raw, 'roster_seq');
  const ciphertextHash = fromHex(raw.ciphertext_hash, 32);
  if (!ciphertextHash) throw invalid('ciphertext_hash must be 32 bytes of lower-case hex');
  const ciphertext = fromHex(raw.ciphertext);
  if (!ciphertext) throw invalid('ciphertext must be lower-case hex');
  const signature = fromHex(raw.signature, 64);
  if (!signature) throw invalid('signature must be 64 bytes of lower-case hex');
  if (typeof raw.op_id !== 'string') throw invalid('op_id must be a string');

  if (kind === 'put') {
    if (keyEpoch === 0) throw invalid('a put needs a key epoch');
    if (ciphertext.length === 0 || ciphertext.length > MAX_OP_CIPHERTEXT_BYTES) {
      throw new OpRefused('op_too_large', `ciphertext must be 1..${MAX_OP_CIPHERTEXT_BYTES} bytes`, true);
    }
    if (!equalBytes(await sha256(ciphertext), ciphertextHash)) throw invalid('ciphertext does not match its hash');
  } else {
    if (ciphertext.length !== 0 || !equalBytes(ciphertextHash, ZERO_HASH)) throw invalid('a tombstone carries no ciphertext');
    if (parents.length === 0) throw invalid('a tombstone needs a parent');
  }

  const enc = new Enc(DOMAIN.op)
    .str(account)
    .str(device)
    .u64(counter)
    .str(collection)
    .str(item)
    .str(raw.revision)
    .u64(parents.length);
  for (const parent of parents) enc.str(parent);
  enc.u8(kind === 'put' ? 1 : 2).u64(keyEpoch).u64(rosterSeq).bytes(ciphertextHash);

  return {
    meta: {
      op_id: raw.op_id,
      account,
      device,
      counter,
      collection,
      item,
      revision: raw.revision,
      parents,
      kind,
      key_epoch: keyEpoch,
      roster_seq: rosterSeq,
      ciphertext_hash: toHex(ciphertextHash),
      signature: toHex(signature),
    },
    account,
    device,
    counter,
    kind,
    ciphertext,
    signature,
    signingBytes: enc.finish(),
    claimedId: raw.op_id,
  };
}

/** The envelope hash the chain covers (ops.rs `envelope_hash`). Equals the op id. */
async function envelopeHash(op: ParsedOp): Promise<Uint8Array> {
  return sha256(new Enc(DOMAIN.opId).bytes(op.signingBytes).bytes(op.signature).finish());
}

interface HeadRow {
  seq: number;
  link: string;
  bytes_cum: number;
}
interface DeviceRow {
  device: string;
  sign_key: string;
  revoked_seq: number | null;
}

export type PushOutcome =
  | { status: 'accepted'; server_seq: number; link: string }
  | { status: 'duplicate'; server_seq: number; link: string }
  | { status: 'rejected'; permanent: boolean; code: string; message: string };

export interface PushResult {
  outcomes: PushOutcome[];
  head_seq: number;
  head_link: string;
}

interface Pending {
  pos: number;
  id: string;
  seq: number;
  link: string;
  stmt: D1PreparedStatement;
}

/**
 * POST /v2/sync/log/push  { ops: [ { seq, prev, op }, ... ] }
 *
 * `op` is a `SignedOp` as rightkit-vault-sync serialises it (ciphertext hex). `seq` is the position the client
 * wants and `prev` the chain link it believes is there. An operation is appended only when `seq` is head + 1 AND
 * `prev` is the stored head link; the check is repeated inside the INSERT, so a concurrent writer cannot make a
 * gap, a fork or a duplicate. Ops in one push must chain from each other; once one is refused, the rest of the
 * push is refused with `chain_mismatch`, so a push lands as a prefix.
 *
 * Idempotent on `op_id`, which the worker recomputes from the signed bytes: a retry of an op already in the log
 * answers `duplicate` with the ORIGINAL position, whatever `seq` and `prev` the retry carries. The worker also
 * refuses: another account's op, a device that is not in the roster or was revoked, a signature that does not
 * verify (when the runtime has Ed25519), a ciphertext that does not match its hash or exceeds 512 KiB, and a
 * push of more than 2 MiB of ciphertext. It stores ciphertext and signed metadata only.
 *
 * D1 cost: 4 prefetch statements, then one INSERT per accepted op (plus 1 read when a concurrent writer won).
 * With admission that is N + 6 at most, the same bound as a v1 save, so `maxSaveRecords` applies unchanged.
 */
export async function pushLog(env: Env, p: Principal, body: unknown, nowMs: number): Promise<PushResult> {
  if (!isObject(body) || !Array.isArray(body.ops)) throw new HttpError(400, 'bad_batch', 'body must be {"ops": [...]}');
  const cfg = config(env);
  if (body.ops.length === 0 || body.ops.length > cfg.maxSaveRecords) {
    throw new HttpError(400, 'bad_batch', `ops must be an array of 1 to ${cfg.maxSaveRecords}`);
  }
  const db = await shardFor(env, p);

  // Parse everything first: no storage is touched for a malformed batch, and ids and devices feed one prefetch.
  const parsed: (ParsedOp | OpRefused)[] = [];
  const asked: { seq: number; prev: Uint8Array | null }[] = [];
  let totalCiphertext = 0;
  for (const item of body.ops) {
    const entry = isObject(item) ? item : {};
    const seq = typeof entry.seq === 'number' && Number.isSafeInteger(entry.seq) && entry.seq >= 1 ? entry.seq : 0;
    asked.push({ seq, prev: fromHex(entry.prev, 32) });
    try {
      const op = await parseOp(entry.op);
      totalCiphertext += op.ciphertext.length;
      parsed.push(op);
    } catch (e) {
      if (e instanceof OpRefused) parsed.push(e);
      else throw e;
    }
  }
  if (totalCiphertext > MAX_PUSH_CIPHERTEXT_BYTES) {
    throw new HttpError(413, 'body_too_large', `at most ${MAX_PUSH_CIPHERTEXT_BYTES} bytes of ciphertext per push`);
  }

  const hashes = await Promise.all(parsed.map((op) => (op instanceof OpRefused ? null : envelopeHash(op))));
  const ids = hashes.map((h) => (h ? toHex(h) : ''));
  const devices = [...new Set(parsed.flatMap((op) => (op instanceof OpRefused ? [] : [op.device])))];
  const [headRes, dupRes, devRes, usedRes] = await db.batch([
    db.prepare('SELECT seq, link, bytes_cum FROM v2_log WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1').bind(p.app, p.accountId),
    db
      .prepare(
        `SELECT op_id, seq, link FROM v2_log
         WHERE app = ?1 AND account_id = ?2 AND op_id IN (SELECT value FROM json_each(?3))`,
      )
      .bind(p.app, p.accountId, JSON.stringify(ids.filter(Boolean))),
    db
      .prepare(
        `SELECT device, sign_key, revoked_seq FROM v2_devices
         WHERE app = ?1 AND account_id = ?2 AND device IN (SELECT value FROM json_each(?3))`,
      )
      .bind(p.app, p.accountId, JSON.stringify(devices)),
    db.prepare('SELECT COALESCE(SUM(size_bytes), 0) AS used FROM records WHERE app = ?1 AND account_id = ?2').bind(p.app, p.accountId),
  ]);
  const head = (headRes!.results[0] as HeadRow | undefined) ?? { seq: 0, link: ZERO_HASH_HEX, bytes_cum: 0 };
  const existing = new Map((dupRes!.results as unknown as { op_id: string; seq: number; link: string }[]).map((r) => [r.op_id, r]));
  const known = new Map((devRes!.results as unknown as DeviceRow[]).map((d) => [d.device, d]));
  let used = head.bytes_cum + (usedRes!.results[0] as { used: number }).used;

  const outcomes: (PushOutcome | null)[] = parsed.map(() => null);
  const pending: Pending[] = [];
  const seenIds = new Set<string>();
  let expectSeq = head.seq;
  let expectLink = head.link;
  const reject = (pos: number, code: string, message: string, permanent: boolean): void => {
    outcomes[pos] = { status: 'rejected', permanent, code, message };
  };

  for (let pos = 0; pos < parsed.length; pos++) {
    const op = parsed[pos]!;
    if (op instanceof OpRefused) {
      reject(pos, op.code, op.message, op.permanent);
      continue;
    }
    const id = ids[pos]!;
    if (id !== op.claimedId) {
      reject(pos, 'op_id_mismatch', 'op_id is not the hash of the signed bytes', true);
      continue;
    }
    const dup = existing.get(id);
    if (dup) {
      outcomes[pos] = { status: 'duplicate', server_seq: dup.seq, link: dup.link };
      continue;
    }
    if (seenIds.has(id)) {
      reject(pos, 'invalid_op', 'op repeated within one push', true);
      continue;
    }
    seenIds.add(id);
    if (op.account !== p.accountId) {
      reject(pos, 'account_mismatch', 'op is for another account', true);
      continue;
    }
    const device = known.get(op.device);
    if (!device) {
      // Not permanent: the roster entry that enrols it may still be on its way.
      reject(pos, 'device_unknown', 'device is not in the roster', false);
      continue;
    }
    if (device.revoked_seq !== null) {
      reject(pos, 'device_revoked', 'device was revoked', true);
      continue;
    }
    const verified = await verifyEd25519(fromHex(device.sign_key, 32)!, op.signingBytes, op.signature);
    if (verified === false) {
      reject(pos, 'bad_signature', 'signature does not verify', true);
      continue;
    }
    const want = asked[pos]!;
    if (want.seq === 0 || !want.prev) {
      reject(pos, 'invalid_op', 'seq and prev are required', true);
      continue;
    }
    if (want.seq !== expectSeq + 1 || toHex(want.prev) !== expectLink) {
      reject(pos, 'chain_mismatch', `log head is ${expectSeq}; pull, then push with seq and prev from the head`, false);
      continue;
    }
    const size = op.ciphertext.length;
    if (cfg.storageCapBytes > 0 && size > 0 && used + size > cfg.storageCapBytes) {
      reject(pos, 'quota_exceeded', 'account storage cap reached', false);
      continue;
    }
    const link = toHex(await chainLink(want.prev, want.seq, hashes[pos]!));
    // ?1..?12: see the migration. The three guards (next seq, stored head link, active device) are the
    // atomic append; the PRIMARY KEY on seq and the UNIQUE on op_id stop any interleaving that slipped past.
    const stmt = db
      .prepare(
        `INSERT INTO v2_log (app, account_id, seq, op_id, link, prev_link, device, size_bytes, bytes_cum, op, ciphertext, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
                COALESCE((SELECT bytes_cum FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), 0) + ?8,
                ?9, ?10, ?11
         WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_log WHERE app = ?1 AND account_id = ?2)
           AND ?6 = COALESCE((SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
           AND EXISTS (SELECT 1 FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?7 AND revoked_seq IS NULL)
         ON CONFLICT DO NOTHING
         RETURNING seq, link`,
      )
      .bind(
        p.app,
        p.accountId,
        want.seq,
        id,
        link,
        expectLink,
        op.device,
        size,
        JSON.stringify(op.meta),
        size > 0 ? toArrayBuffer(op.ciphertext) : null,
        nowMs,
        ZERO_HASH_HEX,
      );
    pending.push({ pos, id, seq: want.seq, link, stmt });
    used += size;
    expectSeq = want.seq;
    expectLink = link;
  }

  let headSeq = head.seq;
  let headLink = head.link;
  if (pending.length > 0) {
    const results = await db.batch(pending.map((w) => w.stmt));
    const lost: Pending[] = [];
    for (let k = 0; k < pending.length; k++) {
      const w = pending[k]!;
      if (results[k]!.results.length === 0) {
        lost.push(w);
        continue;
      }
      outcomes[w.pos] = { status: 'accepted', server_seq: w.seq, link: w.link };
      if (w.seq > headSeq) {
        headSeq = w.seq;
        headLink = w.link;
      }
    }
    if (lost.length > 0) {
      // A concurrent writer, or a revocation, got there first. One read tells which: the op may even be in already.
      const [nowHead, nowDup, nowDevice] = await db.batch([
        db.prepare('SELECT seq, link, bytes_cum FROM v2_log WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1').bind(p.app, p.accountId),
        db
          .prepare(
            `SELECT op_id, seq, link FROM v2_log
             WHERE app = ?1 AND account_id = ?2 AND op_id IN (SELECT value FROM json_each(?3))`,
          )
          .bind(p.app, p.accountId, JSON.stringify(lost.map((w) => w.id))),
        db
          .prepare(
            `SELECT device FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND revoked_seq IS NOT NULL
             AND device IN (SELECT value FROM json_each(?3))`,
          )
          .bind(p.app, p.accountId, JSON.stringify(devices)),
      ]);
      const raced = new Map((nowDup!.results as unknown as { op_id: string; seq: number; link: string }[]).map((r) => [r.op_id, r]));
      const revoked = new Set((nowDevice!.results as unknown as { device: string }[]).map((r) => r.device));
      const fresh = (nowHead!.results[0] as HeadRow | undefined) ?? { seq: 0, link: ZERO_HASH_HEX, bytes_cum: 0 };
      headSeq = fresh.seq;
      headLink = fresh.link;
      for (const w of lost) {
        const dup = raced.get(w.id);
        const op = parsed[w.pos] as ParsedOp;
        if (dup) outcomes[w.pos] = { status: 'duplicate', server_seq: dup.seq, link: dup.link };
        else if (revoked.has(op.device)) reject(w.pos, 'device_revoked', 'device was revoked', true);
        else reject(w.pos, 'chain_mismatch', `log head is ${fresh.seq}; pull, then push with seq and prev from the head`, false);
      }
    }
  }

  const final = outcomes as PushOutcome[];
  event('sync.v2.push', {
    app: p.app,
    accepted: final.filter((o) => o.status === 'accepted').length,
    duplicate: final.filter((o) => o.status === 'duplicate').length,
    rejected: final.filter((o) => o.status === 'rejected').length,
  });
  return { outcomes: final, head_seq: headSeq, head_link: headLink };
}

export interface LogPage {
  ops: { server_seq: number; op: Record<string, unknown> }[];
  head_seq: number;
  head_link: string;
  prev_link: string;
  more: boolean;
  /** The highest checkpoint position `device` acknowledged (0 when none or no device was named). */
  floor: number;
  /** The highest acknowledged checkpoint position of any device of the account. */
  account_floor: number;
}

/**
 * GET /v2/sync/log?after=<seq>&limit=<n>&device=<id>
 *
 * Operations after the cursor with no gap, plus `head_seq`/`head_link` and `prev_link` (the chain link AT the
 * cursor, zeros for 0), which is what lets a client see a fork below its cursor. Rollback guard: the worker
 * never answers from a log whose head is below the highest checkpoint any device of the account has had
 * accepted. That is 409 `log_behind_checkpoint` and nothing is served, so a restored backup or a truncated log
 * cannot be shown to a client as current. A cursor beyond the head is 409 `cursor_ahead`. `device` is advisory
 * (the token is account level): it selects which `floor` is reported and refuses a device already revoked.
 */
export async function pullLog(
  env: Env,
  p: Principal,
  afterParam: string | null,
  limitParam: string | null,
  deviceParam: string | null,
): Promise<LogPage> {
  let after = 0;
  if (afterParam !== null && afterParam !== '') {
    if (!/^[0-9]{1,15}$/.test(afterParam)) throw new HttpError(400, 'bad_cursor', 'after must be a non-negative integer');
    after = Number(afterParam);
  }
  let limit = Math.min(MAX_CHANGES_LIMIT, MAX_LOG_PAGE);
  if (limitParam !== null) {
    const n = Number(limitParam);
    if (!Number.isSafeInteger(n) || n < 1) throw new HttpError(400, 'bad_limit', 'limit must be a positive integer');
    limit = Math.min(n, limit);
  }
  if (deviceParam !== null && !DEVICE.test(deviceParam)) throw new HttpError(400, 'bad_device', 'device must be 32 lower-case hex characters');

  const db = await shardFor(env, p);
  const [headRes, floorRes, linkRes, rowsRes] = await db.batch([
    db.prepare('SELECT seq, link FROM v2_log WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1').bind(p.app, p.accountId),
    db
      .prepare(
        `SELECT COALESCE(MAX(ck_seq), 0) AS account_floor,
                COALESCE(MAX(CASE WHEN device = ?3 THEN ck_seq END), 0) AS device_floor,
                MAX(CASE WHEN device = ?3 AND revoked_seq IS NOT NULL THEN 1 ELSE 0 END) AS device_revoked
         FROM v2_devices WHERE app = ?1 AND account_id = ?2`,
      )
      .bind(p.app, p.accountId, deviceParam ?? ''),
    db.prepare('SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3').bind(p.app, p.accountId, after),
    db
      .prepare(
        `SELECT seq, op, ciphertext, size_bytes FROM v2_log
         WHERE app = ?1 AND account_id = ?2 AND seq > ?3 ORDER BY seq ASC LIMIT ?4`,
      )
      .bind(p.app, p.accountId, after, limit + 1),
  ]);
  const head = (headRes!.results[0] as { seq: number; link: string } | undefined) ?? { seq: 0, link: ZERO_HASH_HEX };
  const floors = floorRes!.results[0] as { account_floor: number; device_floor: number; device_revoked: number | null };
  if (head.seq < floors.account_floor) {
    event('sync.v2.rollback_refused', { app: p.app });
    throw new HttpError(409, 'log_behind_checkpoint', `log head ${head.seq} is below an acknowledged checkpoint at ${floors.account_floor}`);
  }
  if (floors.device_revoked) throw new HttpError(409, 'device_revoked', 'device was revoked');
  if (after > head.seq) throw new HttpError(409, 'cursor_ahead', `cursor ${after} is beyond the log head ${head.seq}`);
  const prevLink = after === 0 ? ZERO_HASH_HEX : (linkRes!.results[0] as { link: string } | undefined)?.link;
  if (prevLink === undefined) throw new HttpError(500, 'log_corrupt', 'chain link missing at cursor');

  const rows = rowsRes!.results as unknown as { seq: number; op: string; ciphertext: unknown; size_bytes: number }[];
  let more = rows.length > limit;
  const ops: LogPage['ops'] = [];
  let bytes = 0;
  for (const row of rows.slice(0, limit)) {
    // The wire carries ciphertext as hex, twice its size.
    if (ops.length > 0 && bytes + row.size_bytes * 2 > PAGE_BYTE_BUDGET) {
      more = true;
      break;
    }
    const blob = toBytes(row.ciphertext);
    ops.push({ server_seq: row.seq, op: { ...(JSON.parse(row.op) as Record<string, unknown>), ciphertext: blob ? toHex(blob) : '' } });
    bytes += row.size_bytes * 2;
  }
  return {
    ops,
    head_seq: head.seq,
    head_link: head.link,
    prev_link: prevLink,
    more,
    floor: deviceParam ? floors.device_floor : 0,
    account_floor: floors.account_floor,
  };
}
