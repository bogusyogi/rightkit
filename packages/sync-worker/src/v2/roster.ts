import { MAX_CHANGES_LIMIT, type Env } from '../env.js';
import { event, HttpError, isObject } from '../http.js';
import { shardFor } from '../shards.js';
import type { Principal } from '../auth.js';
import { deriveDeviceId, Enc, fromHex, sha256, toHex } from './codec.js';
import { verifyEd25519 } from './ed25519.js';
import { DOMAIN, MAX_ACTIVE_DEVICES, MAX_ROSTER_ENTRIES, MAX_ROSTER_ENTRY_BYTES, ZERO_HASH_HEX } from './limits.js';

const DEVICE = /^[0-9a-f]{32}$/;

export interface RosterEntry {
  account: string;
  seq: number;
  prevHash: Uint8Array;
  action: 'Enroll' | 'Revoke';
  device: string;
  signKey: Uint8Array;
  encKey: Uint8Array;
  signer: string;
  logSeq: number;
  logLink: Uint8Array;
  pairing: { nonceNew: number[]; nonceApprover: number[] } | null;
  signature: Uint8Array;
  subjectSignature: Uint8Array;
}

function bad(reason: string): HttpError {
  return new HttpError(400, 'bad_entry', reason);
}

function refused(code: string, message: string): HttpError {
  return new HttpError(422, code, message);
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

function nonce(raw: unknown, key: string): number[] {
  if (!Array.isArray(raw) || raw.length !== 16 || !raw.every((n) => Number.isInteger(n) && n >= 0 && n <= 255)) {
    throw bad(`pairing.${key} must be 16 bytes`);
  }
  return raw as number[];
}

/** Shape of a `RosterEntry` as rightkit-vault-sync serialises it (roster.rs). Throws 400 `bad_entry`. */
export function parseEntry(raw: unknown): RosterEntry {
  if (!isObject(raw)) throw bad('entry must be an object');
  if (typeof raw.account !== 'string') throw bad('account must be a string');
  // rightkit-vault-sync serialises `Action` in snake_case (`enroll`, `revoke`); the worker keeps its own names.
  const action = raw.action === 'enroll' ? 'Enroll' : raw.action === 'revoke' ? 'Revoke' : null;
  if (action === null) throw bad('action must be "enroll" or "revoke"');
  for (const key of ['device', 'signer'] as const) {
    if (typeof raw[key] !== 'string' || !DEVICE.test(raw[key])) throw bad(`${key} must be 32 lower-case hex characters`);
  }
  let pairing: RosterEntry['pairing'] = null;
  if (raw.pairing !== null && raw.pairing !== undefined) {
    if (!isObject(raw.pairing)) throw bad('pairing must be an object or null');
    pairing = { nonceNew: nonce(raw.pairing.nonce_new, 'nonce_new'), nonceApprover: nonce(raw.pairing.nonce_approver, 'nonce_approver') };
  }
  const subject = raw.subject_signature === undefined ? new Uint8Array(0) : fromHex(raw.subject_signature);
  if (!subject || (subject.length !== 0 && subject.length !== 64)) throw bad('subject_signature must be empty or 64 bytes');
  return {
    account: raw.account,
    seq: uint(raw, 'seq', 1),
    prevHash: hex(raw, 'prev_hash', 32),
    action,
    device: raw.device as string,
    signKey: hex(raw, 'sign_key', 32),
    encKey: hex(raw, 'enc_key', 32),
    signer: raw.signer as string,
    logSeq: uint(raw, 'log_seq'),
    logLink: hex(raw, 'log_link', 32),
    pairing,
    signature: hex(raw, 'signature', 64),
    subjectSignature: subject,
  };
}

/** The bytes both signatures cover (roster.rs `signing_bytes`). */
export function entrySigningBytes(e: RosterEntry): Uint8Array {
  const enc = new Enc(DOMAIN.roster)
    .str(e.account)
    .u64(e.seq)
    .bytes(e.prevHash)
    .u8(e.action === 'Enroll' ? 1 : 2)
    .str(e.device)
    .bytes(e.signKey)
    .bytes(e.encKey)
    .str(e.signer)
    .u64(e.logSeq)
    .bytes(e.logLink);
  if (e.pairing === null) enc.u8(0);
  else enc.u8(1).bytes(Uint8Array.from(e.pairing.nonceNew)).bytes(Uint8Array.from(e.pairing.nonceApprover));
  return enc.finish();
}

/** The chain hash of an entry (roster.rs `hash`): covers the signed bytes and both signatures. */
export async function entryHash(e: RosterEntry): Promise<Uint8Array> {
  return sha256(new Enc(DOMAIN.rosterHash).bytes(entrySigningBytes(e)).bytes(e.signature).bytes(e.subjectSignature).finish());
}

interface HeadRow {
  seq: number;
  hash: string;
  log_seq: number;
}
interface DeviceRow {
  device: string;
  sign_key: string;
  revoked_seq: number | null;
}

export type RosterOutcome = 'appended' | 'already_present';

export interface RosterAppendResult {
  outcome: RosterOutcome;
  head_seq: number;
  head_hash: string;
}

/**
 * POST /v2/sync/roster  { entry }
 *
 * The worker keeps the entry whole and acts only on public data: the device id, its Ed25519 public key and
 * whether it was revoked. It checks what it can without any secret: contiguous seq, the hash chain, device id
 * derived from the keys, the signer being an active device, an enrolment not repeating a device, a revocation
 * naming a known active device and not the last one, the log position being the one on this account's chain,
 * and (when the runtime has Ed25519) the signer's signature and the new device's own signature. Clients verify
 * every entry again and pin the root device; the worker never decides who the root is.
 *
 * Answers `{outcome: "appended" | "already_present", head_seq, head_hash}`. A different entry at a taken seq
 * is 409 `seq_taken`; anything else the worker refuses is 422 with a code. Cost: 5 prefetch + 2 write statements
 * (plus the 2 of admission), one extra read only when a concurrent writer won.
 */
export async function appendRoster(env: Env, p: Principal, body: unknown, nowMs: number): Promise<RosterAppendResult> {
  if (!isObject(body) || !isObject(body.entry)) throw new HttpError(400, 'bad_request', 'body must be {"entry": {...}}');
  const entryJson = JSON.stringify(body.entry);
  if (entryJson.length > MAX_ROSTER_ENTRY_BYTES) throw new HttpError(413, 'body_too_large', 'roster entry too large');
  const e = parseEntry(body.entry);
  if (e.account !== p.accountId) throw refused('account_mismatch', 'entry is for another account');

  const hash = toHex(await entryHash(e));
  const db = await shardFor(env, p);
  const logLinkHex = toHex(e.logLink);
  const devices = JSON.stringify([e.signer, e.device]);
  const [headRes, atSeqRes, devicesRes, logRes, activeRes, reuseRes] = await db.batch([
    db.prepare('SELECT seq, hash, log_seq FROM v2_roster WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1').bind(p.app, p.accountId),
    db.prepare('SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3').bind(p.app, p.accountId, e.seq),
    db.prepare(
      `SELECT device, sign_key, revoked_seq FROM v2_devices
       WHERE app = ?1 AND account_id = ?2 AND device IN (SELECT value FROM json_each(?3))`,
    ).bind(p.app, p.accountId, devices),
    db.prepare('SELECT link FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = ?3').bind(p.app, p.accountId, e.logSeq),
    db.prepare('SELECT COUNT(*) AS n FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND revoked_seq IS NULL').bind(p.app, p.accountId),
    // Key reuse (roster.rs `KeyReuse`): any key of this entry already used, in either role, by an enrolled device.
    db
      .prepare(
        `SELECT 1 AS hit FROM v2_roster
         WHERE app = ?1 AND account_id = ?2 AND action = 'Enroll'
           AND (json_extract(entry, '$.sign_key') IN (?3, ?4) OR json_extract(entry, '$.enc_key') IN (?3, ?4)) LIMIT 1`,
      )
      .bind(p.app, p.accountId, toHex(e.signKey), toHex(e.encKey)),
  ]);
  const head = (headRes!.results[0] as HeadRow | undefined) ?? { seq: 0, hash: ZERO_HASH_HEX, log_seq: 0 };

  const present = (atSeqRes!.results[0] as { hash: string } | undefined)?.hash;
  if (present !== undefined) {
    if (present === hash) return { outcome: 'already_present', head_seq: head.seq, head_hash: head.hash };
    throw new HttpError(409, 'seq_taken', 'a different roster entry holds that sequence');
  }
  if (e.seq !== head.seq + 1) throw refused('seq_gap', `next roster sequence is ${head.seq + 1}`);
  if (toHex(e.prevHash) !== head.hash) throw refused('prev_hash_mismatch', 'prev_hash is not the roster head');
  if (e.seq > MAX_ROSTER_ENTRIES) throw refused('roster_full', `at most ${MAX_ROSTER_ENTRIES} roster entries per account`);
  if ((await deriveDeviceId(e.signKey, e.encKey)) !== e.device) throw refused('device_id_mismatch', 'device id does not match its keys');

  // The signed log position must be one this account's chain really has.
  const linkAt = (logRes!.results[0] as { link: string } | undefined)?.link ?? (e.logSeq === 0 ? ZERO_HASH_HEX : null);
  if (linkAt === null || linkAt !== logLinkHex) throw refused('log_position_mismatch', 'log_seq and log_link are not on this account\'s chain');

  const known = new Map((devicesRes!.results as unknown as DeviceRow[]).map((d) => [d.device, d]));
  const subject = known.get(e.device);
  let signerKey: Uint8Array;
  if (e.seq === 1) {
    if (e.action !== 'Enroll' || e.signer !== e.device || e.pairing !== null || e.subjectSignature.length !== 0) {
      throw refused('bad_root', 'the first entry must be a self-enrolment');
    }
    signerKey = e.signKey;
  } else {
    const signer = known.get(e.signer);
    if (!signer) throw refused('signer_unknown', 'signer is not in the roster');
    if (signer.revoked_seq !== null) throw refused('signer_revoked', 'signer was revoked');
    signerKey = fromHex(signer.sign_key, 32)!;
    // Every refusal below mirrors one the client's `Roster::apply` makes. An entry the worker stored and the clients
    // then refuse would sit at the head of an append-only roster and stop every device from syncing.
    if (e.logSeq < head.log_seq) throw refused('log_position_regressed', 'log_seq is below the previous entry\'s');
    if (e.action === 'Enroll') {
      if (subject) throw refused('device_present', 'device is already in the roster; a revoked device returns only with new keys');
      if (reuseRes!.results.length > 0 || toHex(e.signKey) === toHex(e.encKey)) throw refused('key_reuse', 'a key of this device already belongs to a device of the roster');
      if ((activeRes!.results[0] as { n: number }).n >= MAX_ACTIVE_DEVICES) throw refused('too_many_devices', `at most ${MAX_ACTIVE_DEVICES} active devices per account`);
      if (e.pairing === null || e.subjectSignature.length !== 64) throw refused('pairing_required', 'an enrolment needs its pairing proof and the new device\'s signature');
    } else {
      if (e.pairing !== null || e.subjectSignature.length !== 0) throw refused('revocation_fields', 'a revocation carries no pairing proof and no countersignature');
      if (!subject) throw refused('device_unknown', 'revoking a device that is not in the roster');
      if (subject.revoked_seq !== null) throw refused('already_revoked', 'device is already revoked');
      if (subject.sign_key !== toHex(e.signKey)) throw refused('key_mismatch', 'revocation names other keys than the device holds');
      if ((activeRes!.results[0] as { n: number }).n <= 1) throw refused('last_device', 'cannot revoke the last active device');
    }
  }

  const signed = entrySigningBytes(e);
  const ok = await verifyEd25519(signerKey, signed, e.signature);
  if (ok === false) throw refused('bad_signature', 'signer signature does not verify');
  if (e.action === 'Enroll' && e.subjectSignature.length === 64) {
    const own = await verifyEd25519(e.signKey, signed, e.subjectSignature);
    if (own === false) throw refused('bad_subject_signature', 'the new device\'s signature does not verify');
  }

  const sameEntry = `SELECT 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3 AND hash = ?4`;
  const deviceStmt =
    e.action === 'Enroll'
      ? db
          .prepare(
            `INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq)
             SELECT ?1, ?2, ?5, ?6, ?3 WHERE EXISTS (${sameEntry})
             ON CONFLICT (app, account_id, device) DO NOTHING`,
          )
          .bind(p.app, p.accountId, e.seq, hash, e.device, toHex(e.signKey))
      : db
          .prepare(
            `UPDATE v2_devices SET revoked_seq = ?3, revoked_at = ?5
             WHERE app = ?1 AND account_id = ?2 AND device = ?6 AND revoked_seq IS NULL AND EXISTS (${sameEntry})`,
          )
          .bind(p.app, p.accountId, e.seq, hash, nowMs, e.device);
  // The insert is conditional on the chain (seq = head + 1, prev = the stored head hash), so two racing
  // appends cannot both land; the device statement runs only when this entry is the one stored at its seq.
  const results = await db.batch([
    db
      .prepare(
        `INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11
         WHERE ?3 = (SELECT COALESCE(MAX(seq), 0) + 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2)
           AND ?5 = COALESCE((SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3 - 1), ?12)
         ON CONFLICT DO NOTHING
         RETURNING seq`,
      )
      .bind(p.app, p.accountId, e.seq, hash, toHex(e.prevHash), e.action, e.device, e.signer, e.logSeq, entryJson, nowMs, ZERO_HASH_HEX),
    deviceStmt,
  ]);
  if (results[0]!.results.length === 0) {
    // Lost a race. If the winner is this very entry the retry is idempotent; otherwise the seq is taken.
    const row = await db
      .prepare('SELECT hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = ?3')
      .bind(p.app, p.accountId, e.seq)
      .first<{ hash: string }>();
    if (row?.hash === hash) return { outcome: 'already_present', head_seq: e.seq, head_hash: hash };
    throw new HttpError(409, 'seq_taken', 'a different roster entry holds that sequence');
  }
  event('sync.v2.roster_appended', { app: p.app, action: e.action.toLowerCase(), verified: ok === true });
  return { outcome: 'appended', head_seq: e.seq, head_hash: hash };
}

/** GET /v2/sync/roster?after=<seq>&limit=<n>: entries with seq > after, in order, as stored. */
export async function listRoster(
  env: Env,
  p: Principal,
  afterParam: string | null,
  limitParam: string | null,
): Promise<{ entries: unknown[]; head_seq: number; head_hash: string; more: boolean }> {
  let after = 0;
  if (afterParam !== null && afterParam !== '') {
    if (!/^[0-9]{1,15}$/.test(afterParam)) throw new HttpError(400, 'bad_cursor', 'after must be a non-negative integer');
    after = Number(afterParam);
  }
  let limit = MAX_CHANGES_LIMIT;
  if (limitParam !== null) {
    const n = Number(limitParam);
    if (!Number.isSafeInteger(n) || n < 1) throw new HttpError(400, 'bad_limit', 'limit must be a positive integer');
    limit = Math.min(n, MAX_CHANGES_LIMIT);
  }
  const db = await shardFor(env, p);
  const [headRes, rowsRes] = await db.batch([
    db.prepare('SELECT seq, hash FROM v2_roster WHERE app = ?1 AND account_id = ?2 ORDER BY seq DESC LIMIT 1').bind(p.app, p.accountId),
    db
      .prepare('SELECT entry FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq > ?3 ORDER BY seq ASC LIMIT ?4')
      .bind(p.app, p.accountId, after, limit + 1),
  ]);
  const head = (headRes!.results[0] as HeadRow | undefined) ?? { seq: 0, hash: ZERO_HASH_HEX };
  const rows = rowsRes!.results as unknown as { entry: string }[];
  return {
    entries: rows.slice(0, limit).map((r) => JSON.parse(r.entry) as unknown),
    head_seq: head.seq,
    head_hash: head.hash,
    more: rows.length > limit,
  };
}
