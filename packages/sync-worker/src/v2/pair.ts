import { authenticate, type Principal } from '../auth.js';
import type { Env } from '../env.js';
import { admit } from '../guard.js';
import { event, HttpError, isObject, json } from '../http.js';
import { equalBytes, fromHex, sha256, toHex } from './codec.js';
import {
  PAIR_IP_PER_MIN,
  PAIR_LINGER_MS,
  PAIR_MAX_BODY_CHARS,
  PAIR_MAX_MESSAGES,
  PAIR_MAX_REQUEST_BYTES,
  PAIR_OPEN_PER_ACCOUNT,
  PAIR_OPEN_PER_IP,
  PAIR_REQUEST_PER_ACCOUNT,
  PAIR_REQUEST_PER_IP,
  PAIR_TTL_MS,
} from './limits.js';
import { readBounded, shardOf, throttleAccount, throttleIp } from './public.js';

/**
 * Pairing mailboxes. A slot is a relay mailbox of at most PAIR_TTL_MS holding opaque messages. The worker cannot read,
 * reorder or alter them, adds no message of its own, and the secret only keeps strangers out; the short code (checked
 * by the clients) is what makes pairing safe.
 *
 *   POST   /v2/pair/{slot}            Bearer sync token (the approver) {secretHash}: open the slot   -> 201 {expiresAt}
 *   POST   /v2/pair/{slot}/messages   {from, kind, body}                                             -> 201 {n}
 *   GET    /v2/pair/{slot}/messages?after=n                                  -> {messages:[{n,from,kind,body}], expiresAt}
 *   DELETE /v2/pair/{slot}            either side: delete the mailbox                                -> 200 {deleted}
 *
 * The new device authenticates with `Authorization: Pair <invitation secret>` and is `from: "new"`; the approver with
 * its sync token (`Bearer`), the same account that opened the slot, and is `from: "approver"`. Each side reads only the
 * other side's messages.
 */

const SLOT = /^[0-9a-f]{32}$/;
const KINDS = ['request', 'offer', 'reveal', 'draft', 'countersignature', 'bundle'] as const;
type Role = 'new' | 'approver';

interface SlotRow {
  slot: string;
  app: string;
  account_id: string;
  secret_hash: string;
  expires_at: number;
  next_n: number;
  has_request: number;
}

type Credential = { kind: 'pair'; secret: string } | { kind: 'bearer' };

function credentialOf(req: Request): Credential {
  const header = req.headers.get('authorization') ?? '';
  const m = /^Pair ([0-9a-f]{32})$/.exec(header);
  if (m) return { kind: 'pair', secret: m[1]! };
  if (header.startsWith('Bearer ')) return { kind: 'bearer' };
  throw new HttpError(401, 'missing_token', 'a pairing secret or a bearer token is required');
}

/** The approver goes through the normal token check and account budget; the new device through the address budget. */
async function admitCaller(env: Env, req: Request, cred: Credential, nowMs: number): Promise<Principal | undefined> {
  if (cred.kind === 'bearer') {
    const principal = await authenticate(req, env, nowMs);
    await admit(env, principal, 1, nowMs);
    return principal;
  }
  await throttleIp(env, req, 'pair', PAIR_IP_PER_MIN, nowMs);
  return undefined;
}

async function secretHashOf(secretHex: string): Promise<string> {
  return toHex(await sha256(fromHex(secretHex, 16)!));
}

async function roleOf(cred: Credential, principal: Principal | undefined, row: SlotRow): Promise<Role> {
  if (cred.kind === 'pair') {
    const have = fromHex(row.secret_hash, 32);
    const given = fromHex(await secretHashOf(cred.secret), 32)!;
    if (!have || !equalBytes(have, given)) throw new HttpError(401, 'invalid_secret', 'wrong pairing secret');
    return 'new';
  }
  if (!principal || principal.app !== row.app || principal.accountId !== row.account_id) {
    throw new HttpError(403, 'slot_forbidden', 'this slot belongs to another account');
  }
  return 'approver';
}

function slotParam(raw: string): string {
  if (!SLOT.test(raw)) throw new HttpError(400, 'bad_slot', 'slot must be 32 lower-case hex characters');
  return raw;
}

function getSlot(db: D1Database, slot: string): D1PreparedStatement {
  return db
    .prepare('SELECT slot, app, account_id, secret_hash, expires_at, next_n, has_request FROM v2_pair_slots WHERE slot = ?1')
    .bind(slot);
}

function live(row: SlotRow | undefined, nowMs: number): SlotRow {
  if (!row) throw new HttpError(404, 'slot_unknown', 'no such pairing slot');
  if (row.expires_at <= nowMs) throw new HttpError(410, 'pair_expired', 'the pairing slot expired');
  return row;
}

function method(req: Request, ...allowed: string[]): void {
  if (!allowed.includes(req.method)) throw new HttpError(405, 'method_not_allowed', `use ${allowed.join(' or ')}`);
}

export async function routePair(req: Request, env: Env, path: string, url: URL, nowMs: number): Promise<Response> {
  const m = /^\/v2\/pair\/([^/]+)(\/messages)?$/.exec(path);
  if (!m) throw new HttpError(404, 'not_found', 'unknown route');
  const slot = slotParam(m[1]!);
  if (m[2] === undefined) {
    method(req, 'POST', 'DELETE');
    return req.method === 'POST' ? openSlot(env, req, slot, nowMs) : deleteSlot(env, req, slot, nowMs);
  }
  method(req, 'GET', 'POST');
  return req.method === 'POST' ? postMessage(env, req, slot, nowMs) : getMessages(env, req, url, slot, nowMs);
}

async function openSlot(env: Env, req: Request, slot: string, nowMs: number): Promise<Response> {
  if (credentialOf(req).kind !== 'bearer') throw new HttpError(401, 'missing_token', 'the approver opens a slot with its sync token');
  const principal = await authenticate(req, env, nowMs);
  const body = await readBounded(req, 1024);
  await admit(env, principal, 1, nowMs);
  await throttleIp(env, req, 'pair_open', PAIR_OPEN_PER_IP, nowMs);
  await throttleAccount(env, principal.app, principal.accountId, 'pair_open', PAIR_OPEN_PER_ACCOUNT, nowMs);
  if (!isObject(body) || typeof body.secretHash !== 'string' || !fromHex(body.secretHash, 32)) {
    throw new HttpError(400, 'bad_request', 'body must be {"secretHash": 64 lower-case hex characters}');
  }
  const secretHash = body.secretHash;
  const db = await shardOf(env, 'pair-slot', slot);
  const expiresAt = nowMs + PAIR_TTL_MS;
  // An expired slot with this id is swept first; an unexpired one is never replaced.
  const results = await db.batch([
    db
      .prepare(
        `DELETE FROM v2_pair_messages WHERE slot = ?1 AND slot IN (SELECT slot FROM v2_pair_slots WHERE slot = ?1 AND expires_at <= ?2)`,
      )
      .bind(slot, nowMs),
    db.prepare('DELETE FROM v2_pair_slots WHERE slot = ?1 AND expires_at <= ?2').bind(slot, nowMs),
    db
      .prepare(
        `INSERT INTO v2_pair_slots (slot, app, account_id, secret_hash, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (slot) DO NOTHING RETURNING slot`,
      )
      .bind(slot, principal.app, principal.accountId, secretHash, nowMs, expiresAt),
  ]);
  if (results[2]!.results.length === 0) {
    const row = await getSlot(db, slot).first<SlotRow>();
    // The same approver repeating the same open (a retry) gets the original expiry.
    if (row && row.app === principal.app && row.account_id === principal.accountId && row.secret_hash === secretHash) {
      return json({ expiresAt: row.expires_at }, 200);
    }
    throw new HttpError(409, 'slot_taken', 'that slot id is in use');
  }
  event('sync.v2.pair_opened', { app: principal.app });
  return json({ expiresAt }, 201);
}

async function postMessage(env: Env, req: Request, slot: string, nowMs: number): Promise<Response> {
  const cred = credentialOf(req);
  const principal = await admitCaller(env, req, cred, nowMs);
  const raw = await readBounded(req, PAIR_MAX_REQUEST_BYTES);
  if (!isObject(raw) || (raw.from !== 'new' && raw.from !== 'approver') || typeof raw.kind !== 'string' || typeof raw.body !== 'string') {
    throw new HttpError(400, 'bad_request', 'body must be {"from", "kind", "body"}');
  }
  const kind = raw.kind;
  if (!(KINDS as readonly string[]).includes(kind)) throw new HttpError(400, 'bad_kind', 'unknown message kind');
  if (raw.body.length > PAIR_MAX_BODY_CHARS) throw new HttpError(413, 'body_too_large', 'message body too large');
  if (kind === 'request' && raw.from !== 'new') throw new HttpError(400, 'bad_kind', 'only the new device sends a request');

  const db = await shardOf(env, 'pair-slot', slot);
  const row = live((await getSlot(db, slot).first<SlotRow>()) ?? undefined, nowMs);
  const role = await roleOf(cred, principal, row);
  if (raw.from !== role) throw new HttpError(400, 'bad_sender', '`from` does not match the credential');
  if (kind === 'request') {
    await throttleIp(env, req, 'pair_request', PAIR_REQUEST_PER_IP, nowMs);
    await throttleAccount(env, row.app, row.account_id, 'pair_request', PAIR_REQUEST_PER_ACCOUNT, nowMs);
  }

  // One batch is one transaction: the message takes n = next_n only while the slot is live, not full and (for a
  // request) has no request yet, and the counter moves only when that message exists.
  const [inserted] = await db.batch([
    db
      .prepare(
        `INSERT INTO v2_pair_messages (slot, n, sender, kind, body, created_at)
         SELECT s.slot, s.next_n, ?2, ?3, ?4, ?5 FROM v2_pair_slots s
         WHERE s.slot = ?1 AND s.expires_at > ?5 AND s.next_n <= ?6 AND (?3 <> 'request' OR s.has_request = 0)
         RETURNING n`,
      )
      .bind(slot, role, kind, raw.body, nowMs, PAIR_MAX_MESSAGES),
    db
      .prepare(
        `UPDATE v2_pair_slots SET next_n = next_n + 1, has_request = CASE WHEN ?2 = 'request' THEN 1 ELSE has_request END
         WHERE slot = ?1 AND EXISTS (SELECT 1 FROM v2_pair_messages m WHERE m.slot = ?1 AND m.n = v2_pair_slots.next_n)`,
      )
      .bind(slot, kind),
  ]);
  const n = (inserted!.results[0] as { n: number } | undefined)?.n;
  if (n === undefined) {
    const now = await getSlot(db, slot).first<SlotRow>();
    live(now ?? undefined, nowMs);
    if (kind === 'request' && now!.has_request === 1) throw new HttpError(409, 'request_exists', 'this slot already has a request');
    throw new HttpError(409, 'mailbox_full', `at most ${PAIR_MAX_MESSAGES} messages per slot`);
  }
  return json({ n }, 201);
}

async function getMessages(env: Env, req: Request, url: URL, slot: string, nowMs: number): Promise<Response> {
  const cred = credentialOf(req);
  const principal = await admitCaller(env, req, cred, nowMs);
  const afterParam = url.searchParams.get('after');
  let after = 0;
  if (afterParam !== null && afterParam !== '') {
    if (!/^[0-9]{1,9}$/.test(afterParam)) throw new HttpError(400, 'bad_cursor', 'after must be a non-negative integer');
    after = Number(afterParam);
  }
  const db = await shardOf(env, 'pair-slot', slot);
  const [slotRes, msgRes] = await db.batch([
    getSlot(db, slot),
    db
      .prepare('SELECT n, sender, kind, body FROM v2_pair_messages WHERE slot = ?1 AND n > ?2 ORDER BY n ASC LIMIT ?3')
      .bind(slot, after, PAIR_MAX_MESSAGES),
  ]);
  const row = live(slotRes!.results[0] as SlotRow | undefined, nowMs);
  const role = await roleOf(cred, principal, row);
  const rows = (msgRes!.results as unknown as { n: number; sender: Role; kind: string; body: string }[]).filter((r) => r.sender !== role);
  let expiresAt = row.expires_at;
  // The new device has the bundle: the mailbox is done. Keep it a minute for a retried poll, then it is expired.
  if (role === 'new' && rows.some((r) => r.kind === 'bundle')) {
    expiresAt = Math.min(expiresAt, nowMs + PAIR_LINGER_MS);
    if (expiresAt < row.expires_at) {
      await db.prepare('UPDATE v2_pair_slots SET expires_at = ?2 WHERE slot = ?1 AND expires_at > ?2').bind(slot, expiresAt).run();
    }
  }
  return json({ messages: rows.map((r) => ({ n: r.n, from: r.sender, kind: r.kind, body: r.body })), expiresAt });
}

async function deleteSlot(env: Env, req: Request, slot: string, nowMs: number): Promise<Response> {
  const cred = credentialOf(req);
  const principal = await admitCaller(env, req, cred, nowMs);
  const db = await shardOf(env, 'pair-slot', slot);
  const row = live((await getSlot(db, slot).first<SlotRow>()) ?? undefined, nowMs);
  await roleOf(cred, principal, row);
  await db.batch([
    db.prepare('DELETE FROM v2_pair_messages WHERE slot = ?1').bind(slot),
    db.prepare('DELETE FROM v2_pair_slots WHERE slot = ?1').bind(slot),
  ]);
  return json({ deleted: true });
}
