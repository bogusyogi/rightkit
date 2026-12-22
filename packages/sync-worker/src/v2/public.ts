import type { Principal } from '../auth.js';
import { encodeBase64, sha256Hex } from '../base64.js';
import { RATE_WINDOW_MS, type Env } from '../env.js';
import { HttpError } from '../http.js';
import { shardBinding, shardCount, shardFor, shardIndex } from '../shards.js';
import { toHex } from './codec.js';

/**
 * Helpers for the routes that have no sync token (/v2/pair for the new device, /v2/recovery): a bounded body reader,
 * per-address and per-account fixed-window counters in D1 (`v2_throttle`), and random ids.
 */

/** Read and parse a JSON body of at most `maxBytes`, refusing a longer one without buffering all of it. */
export async function readBounded(req: Request, maxBytes: number): Promise<unknown> {
  const declared = Number(req.headers.get('content-length') ?? '0');
  if (declared > maxBytes) throw new HttpError(413, 'body_too_large', 'request body too large');
  const reader = req.body?.getReader();
  const chunks: Uint8Array[] = [];
  let total = 0;
  if (reader) {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      total += value.byteLength;
      if (total > maxBytes) {
        void reader.cancel();
        throw new HttpError(413, 'body_too_large', 'request body too large');
      }
      chunks.push(value);
    }
  }
  const all = new Uint8Array(total);
  let at = 0;
  for (const c of chunks) {
    all.set(c, at);
    at += c.byteLength;
  }
  try {
    return JSON.parse(new TextDecoder('utf-8', { fatal: true, ignoreBOM: false }).decode(all));
  } catch {
    throw new HttpError(400, 'bad_json', 'request body is not valid JSON');
  }
}

export function randomHex(bytes: number): string {
  return toHex(crypto.getRandomValues(new Uint8Array(bytes)));
}

export function encodeBase64Url(bytes: Uint8Array): string {
  return encodeBase64(bytes).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

/** A truncated hash of the client address. The address itself is never stored or logged. */
async function addressKey(req: Request): Promise<string> {
  const ip = req.headers.get('cf-connecting-ip') ?? 'unknown';
  return (await sha256Hex(`rightkit-address|${ip}`)).slice(0, 32);
}

/** The shard of an (app, account), for the rows that belong to the account. */
export function homeShard(env: Env, app: string, accountId: string): Promise<D1Database> {
  const principal: Principal = { app, accountId, iat: 0 };
  return shardFor(env, principal);
}

/** The shard of a value that is not an account (a slot id, a token hash, an address key). */
export async function shardOf(env: Env, namespace: string, value: string): Promise<D1Database> {
  return shardBinding(env, await shardIndex(namespace, value, shardCount(env)));
}

export function limited(nowMs: number): HttpError {
  const windowStart = Math.floor(nowMs / RATE_WINDOW_MS) * RATE_WINDOW_MS;
  const retryAfter = Math.max(1, Math.ceil((windowStart + RATE_WINDOW_MS - nowMs) / 1000));
  return new HttpError(429, 'rate_limited', 'too many requests', retryAfter);
}

export const BUMP_SQL = `INSERT INTO v2_throttle (scope, key, window_start, count) VALUES (?1, ?2, ?3, 1)
   ON CONFLICT (scope, key, window_start) DO UPDATE SET count = count + 1
   RETURNING count`;

export function windowStart(nowMs: number): number {
  return Math.floor(nowMs / RATE_WINDOW_MS) * RATE_WINDOW_MS;
}

async function bump(db: D1Database, scope: string, key: string, limit: number, nowMs: number): Promise<void> {
  const res = await db.prepare(BUMP_SQL).bind(scope, key, windowStart(nowMs)).all<{ count: number }>();
  if ((res.results[0]?.count ?? 1) > limit) throw limited(nowMs);
}

/** Count one request of this client address against `limit` per minute. 429 `rate_limited` above it. */
export async function throttleIp(env: Env, req: Request, scope: string, limit: number, nowMs: number): Promise<void> {
  const key = await addressKey(req);
  await bump(await shardOf(env, 'throttle', key), `ip_${scope}`, key, limit, nowMs);
}

/** Count one request for this account, or for `part` of it, against `limit` per minute, on the account's home shard. */
export async function throttleAccount(env: Env, app: string, accountId: string, scope: string, limit: number, nowMs: number, part = ''): Promise<void> {
  await bump(await homeShard(env, app, accountId), `acct_${scope}`, `${app}|${accountId}${part && `|${part}`}`, limit, nowMs);
}
