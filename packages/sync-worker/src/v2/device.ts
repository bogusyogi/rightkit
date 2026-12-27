import { AUDIENCE, SCOPE } from '../auth.js';
import { config, type Env } from '../env.js';
import { event, HttpError, isObject, json } from '../http.js';
import { Enc, fromHex } from './codec.js';
import { ed25519Available, verifyEd25519 } from './ed25519.js';
import {
  DEVICE_ACCOUNT_PER_MIN,
  DEVICE_CHALLENGE_TTL_MS,
  DEVICE_IP_PER_MIN,
  DEVICE_SESSION_TTL_S,
  DOMAIN,
  RECOVERY_SMALL_BODY_BYTES,
} from './limits.js';
import { encodeBase64Url, homeShard, randomHex, readBounded, throttleAccount, throttleIp } from './public.js';

/**
 * Sign-in of an enrolled device with its own key, so no long-lived sync token has to be stored on it.
 *
 *   POST /v2/device/challenge {account, device}                       -> {challenge, audience, expiresAt}
 *   POST /v2/device/session   {account, device, challenge, signature} -> {token, expiresIn}
 *
 * The signature is over rightkit-vault-sync `session_bytes` (session.rs): its own domain, the account, the device, the
 * challenge, this server's origin and the expiry. The key is the one the account's signed roster gave the device, and a
 * revoked device gets nothing. A challenge is random, bound to the account and device, single use (deleted when
 * presented, whatever the outcome) and lasts 2 minutes. Every failure is the same `401 device_refused`, so an unknown
 * account, an unknown or revoked device and a wrong signature look alike.
 *
 * The token is a sync token of 10 minutes that names the device, and `admit` (guard.ts) refuses it on every route once the
 * device is revoked. The first device of an account has no roster yet: it starts with a token from the account backend.
 * That one names no device and lasts up to 24 hours (MAX_TOKEN_LIFETIME_S); once the account has a device list it no
 * longer opens the attached files or changes the recovery code, but a revoked device that kept one can still read the
 * ciphertext log until it runs out. The backend must stop issuing them to a device that is gone.
 *
 * The per-minute limit counts one device of one account, so somebody who knows only the account's id cannot use it up.
 */

const ACCOUNT = /^[A-Za-z0-9._:@-]{1,128}$/;
const DEVICE = /^[0-9a-f]{32}$/;
const encoder = new TextEncoder();
/** A valid point and a zero signature, verified when there is no real key so the work is the same. */
const DUMMY_KEY = Uint8Array.of(1, ...new Array<number>(31).fill(0));
const DUMMY_SIGNATURE = new Uint8Array(64);

const refused = (): HttpError => new HttpError(401, 'device_refused', 'device sign-in failed');

async function named(env: Env, req: Request, nowMs: number): Promise<{ body: Record<string, unknown>; account: string; device: string }> {
  await throttleIp(env, req, 'device', DEVICE_IP_PER_MIN, nowMs);
  const body = await readBounded(req, RECOVERY_SMALL_BODY_BYTES);
  if (!isObject(body) || typeof body.account !== 'string' || !ACCOUNT.test(body.account)) {
    throw new HttpError(400, 'bad_request', 'account is required');
  }
  if (typeof body.device !== 'string' || !DEVICE.test(body.device)) throw new HttpError(400, 'bad_request', 'device must be 32 lower-case hex characters');
  await throttleAccount(env, config(env).recoveryApp, body.account, 'device', DEVICE_ACCOUNT_PER_MIN, nowMs, body.device);
  return { body, account: body.account, device: body.device };
}

export async function routeDevice(req: Request, env: Env, path: string, nowMs: number): Promise<Response> {
  const app = config(env).recoveryApp;
  if (!config(env).allowedApps.has(app)) throw new HttpError(403, 'app_not_allowed', 'device sign-in is not enabled on this worker');
  if (path !== '/v2/device/challenge' && path !== '/v2/device/session') throw new HttpError(404, 'not_found', 'unknown route');
  if (req.method !== 'POST') throw new HttpError(405, 'method_not_allowed', 'use POST');
  return path === '/v2/device/challenge' ? challenge(req, env, app, nowMs) : session(req, env, app, nowMs);
}

async function challenge(req: Request, env: Env, app: string, nowMs: number): Promise<Response> {
  const { account, device } = await named(env, req, nowMs);
  const id = randomHex(32);
  const expiresAt = nowMs + DEVICE_CHALLENGE_TTL_MS;
  await (await homeShard(env, app, account))
    .prepare(
      `INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at) VALUES (?1, 'device', ?2, ?3, ?4, 0, ?5, ?6)`,
    )
    .bind(id, app, account, device, nowMs, expiresAt)
    .run();
  return json({ challenge: id, audience: new URL(req.url).origin, expiresAt });
}

async function session(req: Request, env: Env, app: string, nowMs: number): Promise<Response> {
  const { body, account, device } = await named(env, req, nowMs);
  const id = fromHex(body.challenge, 32);
  const signature = fromHex(body.signature, 64);
  if (!id || !signature) throw new HttpError(400, 'bad_request', 'challenge and signature must be lower-case hex');
  // A signature that cannot be checked must not open a session, whatever REQUIRE_ED25519 says.
  if (!(await ed25519Available())) throw new HttpError(501, 'signature_unavailable', 'this runtime cannot verify Ed25519 signatures');

  const cfg = config(env);
  const db = await homeShard(env, app, account);
  const stmts: D1PreparedStatement[] = [
    db
      .prepare(
        `DELETE FROM v2_recovery_tokens WHERE id = ?1 AND kind = 'device' AND app = ?2 AND account_id = ?3 AND lookup = ?4 AND expires_at > ?5 RETURNING expires_at`,
      )
      .bind(body.challenge, app, account, device, nowMs),
    db.prepare('SELECT sign_key FROM v2_devices WHERE app = ?1 AND account_id = ?2 AND device = ?3 AND revoked_seq IS NULL').bind(app, account, device),
  ];
  if (cfg.deploymentMode === 'single-owner') {
    stmts.push(db.prepare('SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1'));
  }
  const results = await db.batch(stmts);
  const taken = results[0]!;
  const known = results[1]!;
  const ownerOk =
    cfg.deploymentMode !== 'single-owner' ||
    (() => {
      const owner = results[2]?.results[0] as { app: string; account_id: string } | undefined;
      return owner !== undefined && owner.app === app && owner.account_id === account;
    })();
  const expiresAt = (taken.results[0] as { expires_at: number } | undefined)?.expires_at;
  const key = ownerOk ? fromHex((known.results[0] as { sign_key: string } | undefined)?.sign_key, 32) : null;
  const signed = new Enc(DOMAIN.deviceSession)
    .str(account)
    .str(device)
    .bytes(id)
    .str(new URL(req.url).origin)
    .u64(expiresAt ?? 0)
    .finish();
  const ok = await verifyEd25519(key ?? DUMMY_KEY, signed, key ? signature : DUMMY_SIGNATURE);
  if (expiresAt === undefined || !key || ok !== true) {
    event('sync.v2.device_refused', {});
    throw refused();
  }
  const token = await mintDeviceToken(env, app, account, device, Math.floor(nowMs / 1000));
  event('sync.v2.device_session', {});
  return json({ token, expiresIn: DEVICE_SESSION_TTL_S });
}

/** The device-bound sync JWT `authenticate` (auth.ts) accepts, signed with the current secret. */
export async function mintDeviceToken(env: Env, app: string, account: string, device: string, nowS: number): Promise<string> {
  const part = (v: unknown): string => encodeBase64Url(encoder.encode(JSON.stringify(v)));
  const input = `${part({ alg: 'HS256', typ: 'JWT' })}.${part({ sub: account, app, aud: AUDIENCE, scp: SCOPE, dev: device, iat: nowS, exp: nowS + DEVICE_SESSION_TTL_S })}`;
  const key = await crypto.subtle.importKey('raw', encoder.encode(env.SYNC_JWT_SECRET), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  return `${input}.${encodeBase64Url(new Uint8Array(await crypto.subtle.sign('HMAC', key, encoder.encode(input))))}`;
}
