import { authenticate } from '../auth.js';
import { decodeBase64Url, sha256Hex } from '../base64.js';
import { config, type Env } from '../env.js';
import { admit } from '../guard.js';
import { event, HttpError, isObject, json } from '../http.js';
import { fromHex } from './codec.js';
import { ed25519Available, verifyEd25519 } from './ed25519.js';
import {
  RECOVERY_ACCOUNT_PER_MIN,
  RECOVERY_BUNDLE_MAX_CHARS,
  RECOVERY_CHALLENGE_TTL_MS,
  RECOVERY_ENROLL_BYTES,
  RECOVERY_IP_PER_MIN,
  RECOVERY_LOCK_AFTER,
  RECOVERY_LOCK_BASE_MS,
  RECOVERY_LOCK_MAX_MS,
  RECOVERY_MAX_STATEMENTS,
  RECOVERY_MAX_STEP,
  RECOVERY_MAX_WEBAUTHN,
  RECOVERY_META_BYTES,
  RECOVERY_REGISTER_BYTES,
  RECOVERY_SESSION_TTL_MS,
  RECOVERY_SMALL_BODY_BYTES,
  RECOVERY_STATEMENT_BYTES,
  MAX_ROSTER_ENTRIES,
} from './limits.js';
import {
  BUMP_SQL,
  encodeBase64Url,
  homeShard,
  limited,
  randomHex,
  readBounded,
  shardOf,
  throttleIp,
  windowStart,
} from './public.js';
import { appendRoster } from './roster.js';
import { importable, verifyAssertion, type StoredCredential } from './webauthn.js';

/**
 * Recovery sign-in with a recovery code or an independent authenticator. Client contract: web/src/enroll/transport.ts.
 *
 *   POST /v2/recovery/challenge           {account, lookup}                       -> {challenge, audience, expiresAt}
 *   POST /v2/recovery/session             {account, lookup, challenge, signature} -> {token, expiresAt, scope:"recovery"}
 *   POST /v2/recovery/webauthn/challenge  {account}                  -> {challenge, audience, expiresAt, credentialIds}
 *   POST /v2/recovery/webauthn/session    {account, challenge, assertion}         -> {token, expiresAt, scope:"recovery"}
 *   GET  /v2/recovery/bundle              Bearer recovery token -> {meta, roster, generation, statements}
 *   POST /v2/recovery/enroll              Bearer recovery token {entry, statement, newVerifier}   -> 201
 *   POST /v2/recovery/register            Bearer SYNC token (a signed-in device) {verifier, meta, generation, webauthn?} -> 200
 *                                         (webauthn absent: the stored authenticators are kept; [] clears them)
 *
 * `register` is not in the client contract: the verifier, the vault header and the authenticator keys have to reach the
 * worker from a device that already holds the account, and no route did that. Times are unix milliseconds.
 *
 * The worker stores a verifier (an Ed25519 public key), never the code. A challenge is random, bound to the account and
 * lookup, single use (deleted when presented, whatever the outcome) and expires in 2 minutes. A session proof is checked
 * against the verifier the worker holds, over the exact bytes the client signs. Every failure of a session route is the
 * same `401 recovery_failed`, so an unknown account, an unknown code and a wrong signature look alike; failures count
 * toward a per-account lockout that doubles. The recovery token is opaque (its hash is stored), lasts 15 minutes and is
 * accepted by `bundle` and `enroll` only. `enroll` consumes one use of the code: the verifier must be replaced by a new
 * one, and the old session, the old code and every other session issued under that generation stop working.
 */

const ACCOUNT = /^[A-Za-z0-9._:@-]{1,128}$/;
const PROOF_DOMAIN = 'rightpass-recovery/1 proof\0';
const encoder = new TextEncoder();
/** A valid compressed point and a zero signature, verified when no real verifier exists so the work is the same. */
const DUMMY_KEY = Uint8Array.of(1, ...new Array<number>(31).fill(0));
const DUMMY_SIGNATURE = new Uint8Array(64);

const appOf = (env: Env): string => config(env).recoveryApp;

function method(req: Request, ...allowed: string[]): void {
  if (!allowed.includes(req.method)) throw new HttpError(405, 'method_not_allowed', `use ${allowed.join(' or ')}`);
}

const bad = (message: string): HttpError => new HttpError(400, 'bad_request', message);
const failed = (): HttpError => new HttpError(401, 'recovery_failed', 'recovery failed');

function accountOf(body: unknown): { body: Record<string, unknown>; account: string } {
  if (!isObject(body) || typeof body.account !== 'string' || !ACCOUNT.test(body.account)) throw bad('account is required');
  return { body, account: body.account };
}

function hex(v: unknown, bytes: number, what: string): string {
  if (!fromHex(v, bytes)) throw bad(`${what} must be ${bytes} bytes of lower-case hex`);
  return v as string;
}

interface RecoveryRow {
  verifier: string;
  generation: number;
  state: string;
  meta: string;
  statements: string;
  webauthn: string;
}

interface LockRow {
  strikes: number;
  until: number;
  count: number;
}

const ROW_SQL = 'SELECT verifier, generation, state, meta, statements, webauthn FROM v2_recovery WHERE app = ?1 AND account_id = ?2';

export async function routeRecovery(req: Request, env: Env, path: string, _url: URL, nowMs: number): Promise<Response> {
  if (!config(env).allowedApps.has(appOf(env))) throw new HttpError(403, 'app_not_allowed', 'recovery is not enabled on this worker');
  switch (path) {
    case '/v2/recovery/challenge':
      method(req, 'POST');
      return challengeRoute(env, req, nowMs, 'challenge');
    case '/v2/recovery/webauthn/challenge':
      method(req, 'POST');
      return challengeRoute(env, req, nowMs, 'webauthn');
    case '/v2/recovery/session':
      method(req, 'POST');
      return proofSession(env, req, nowMs);
    case '/v2/recovery/webauthn/session':
      method(req, 'POST');
      return webauthnSession(env, req, nowMs);
    case '/v2/recovery/bundle':
      method(req, 'GET');
      return bundle(env, req, nowMs);
    case '/v2/recovery/enroll':
      method(req, 'POST');
      return enroll(env, req, nowMs);
    case '/v2/recovery/register':
      method(req, 'POST');
      return register(env, req, nowMs);
    default:
      throw new HttpError(404, 'not_found', 'unknown route');
  }
}

/** Count this attempt for the account and refuse while it is locked out. Returns the lockout row, if any. */
async function gate(env: Env, account: string, nowMs: number): Promise<LockRow | null> {
  const db = await homeShard(env, appOf(env), account);
  const key = `${appOf(env)}|${account}`;
  const [counted, lock] = await db.batch([
    db.prepare(BUMP_SQL).bind('acct_recovery', key, windowStart(nowMs)),
    db.prepare("SELECT strikes, until, count FROM v2_throttle WHERE scope = 'rec_lock' AND key = ?1 AND window_start = 0").bind(key),
  ]);
  if (((counted!.results[0] as { count: number } | undefined)?.count ?? 1) > RECOVERY_ACCOUNT_PER_MIN) throw limited(nowMs);
  const row = (lock!.results[0] as LockRow | undefined) ?? null;
  if (row && row.until > nowMs) {
    throw new HttpError(429, 'rate_limited', 'too many failed attempts', Math.max(1, Math.ceil((row.until - nowMs) / 1000)));
  }
  return row;
}

/** One failed proof: count it, start or double the lockout, and answer the uniform 401. */
async function fail(env: Env, account: string, prior: LockRow | null, nowMs: number): Promise<never> {
  const quiet = prior !== null && prior.count < nowMs - RECOVERY_LOCK_MAX_MS;
  const strikes = (prior && !quiet ? prior.strikes : 0) + 1;
  const until =
    strikes >= RECOVERY_LOCK_AFTER ? nowMs + Math.min(RECOVERY_LOCK_BASE_MS * 2 ** Math.min(strikes - RECOVERY_LOCK_AFTER, 20), RECOVERY_LOCK_MAX_MS) : 0;
  const db = await homeShard(env, appOf(env), account);
  await db
    .prepare(
      `INSERT INTO v2_throttle (scope, key, window_start, count, strikes, until) VALUES ('rec_lock', ?1, 0, ?2, ?3, ?4)
       ON CONFLICT (scope, key, window_start) DO UPDATE SET count = excluded.count, strikes = excluded.strikes, until = excluded.until`,
    )
    .bind(`${appOf(env)}|${account}`, nowMs, strikes, until)
    .run();
  event('sync.v2.recovery_failed', { strikes });
  throw failed();
}

async function challengeRoute(env: Env, req: Request, nowMs: number, kind: 'challenge' | 'webauthn'): Promise<Response> {
  await throttleIp(env, req, 'recovery', RECOVERY_IP_PER_MIN, nowMs);
  const { body, account } = accountOf(await readBounded(req, RECOVERY_SMALL_BODY_BYTES));
  const lookup = kind === 'challenge' ? hex(body.lookup, 32, 'lookup') : '';
  await gate(env, account, nowMs);

  const db = await homeShard(env, appOf(env), account);
  const id = randomHex(32);
  const expiresAt = nowMs + RECOVERY_CHALLENGE_TTL_MS;
  const [, row] = await db.batch([
    db
      .prepare(
        `INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)`,
      )
      .bind(id, kind, appOf(env), account, lookup, nowMs, expiresAt),
    db.prepare('SELECT webauthn FROM v2_recovery WHERE app = ?1 AND account_id = ?2').bind(appOf(env), account),
  ]);
  const audience = new URL(req.url).origin;
  if (kind === 'challenge') return json({ challenge: id, audience, expiresAt });

  // An account with no registered authenticator gets one decoy id, derived from a server secret, so the answer does
  // not reveal whether the account exists or has an authenticator.
  const stored = row!.results[0] as { webauthn: string } | undefined;
  let ids = stored ? (JSON.parse(stored.webauthn) as StoredCredential[]).map((c) => c.id) : [];
  if (ids.length === 0) ids = [await decoyId(env, account)];
  return json({ challenge: id, audience, expiresAt, credentialIds: ids });
}

async function decoyId(env: Env, account: string): Promise<string> {
  const key = await crypto.subtle.importKey('raw', encoder.encode(env.SYNC_JWT_SECRET), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
  const mac = new Uint8Array(await crypto.subtle.sign('HMAC', key, encoder.encode(`rightpass-webauthn-decoy|${account}`)));
  return encodeBase64Url(mac);
}

/** Delete the presented challenge (one use, whatever happens next) and read the account's recovery row. */
async function takeChallenge(
  env: Env,
  kind: 'challenge' | 'webauthn',
  account: string,
  challenge: string,
  lookup: string,
  nowMs: number,
): Promise<{ expiresAt: number; row: RecoveryRow } | null> {
  const db = await homeShard(env, appOf(env), account);
  const [taken, rec] = await db.batch([
    db
      .prepare(
        `DELETE FROM v2_recovery_tokens WHERE id = ?1 AND kind = ?2 AND app = ?3 AND account_id = ?4 AND lookup = ?5 AND expires_at > ?6 RETURNING expires_at`,
      )
      .bind(challenge, kind, appOf(env), account, lookup, nowMs),
    db.prepare(ROW_SQL).bind(appOf(env), account),
  ]);
  const t = taken!.results[0] as { expires_at: number } | undefined;
  const row = rec!.results[0] as RecoveryRow | undefined;
  if (!t || !row || row.state !== 'active') return null;
  return { expiresAt: t.expires_at, row };
}

async function mintSession(env: Env, account: string, generation: number, nowMs: number): Promise<Response> {
  const token = encodeBase64Url(crypto.getRandomValues(new Uint8Array(32)));
  const id = await sha256Hex(`rightpass-recovery-session|${token}`);
  const expiresAt = nowMs + RECOVERY_SESSION_TTL_MS;
  await (await shardOf(env, 'recovery-token', id))
    .prepare(
      `INSERT INTO v2_recovery_tokens (id, kind, app, account_id, lookup, generation, created_at, expires_at) VALUES (?1, 'session', ?2, ?3, '', ?4, ?5, ?6)`,
    )
    .bind(id, appOf(env), account, generation, nowMs, expiresAt)
    .run();
  // A good sign-in clears the account's failure count.
  await (await homeShard(env, appOf(env), account))
    .prepare("DELETE FROM v2_throttle WHERE scope = 'rec_lock' AND key = ?1")
    .bind(`${appOf(env)}|${account}`)
    .run();
  event('sync.v2.recovery_session', { generation });
  return json({ token, expiresAt, scope: 'recovery' });
}

async function proofSession(env: Env, req: Request, nowMs: number): Promise<Response> {
  await throttleIp(env, req, 'recovery', RECOVERY_IP_PER_MIN, nowMs);
  const { body, account } = accountOf(await readBounded(req, RECOVERY_SMALL_BODY_BYTES));
  const lookup = hex(body.lookup, 32, 'lookup');
  const challenge = hex(body.challenge, 32, 'challenge');
  const signature = fromHex(body.signature, 64);
  if (!signature) throw bad('signature must be 64 bytes of lower-case hex');
  // Without Ed25519 the proof cannot be checked, and a proof that is not checked must not open a session.
  if (!(await ed25519Available())) throw new HttpError(501, 'signature_unavailable', 'this runtime cannot verify Ed25519 signatures');
  const prior = await gate(env, account, nowMs);

  const taken = await takeChallenge(env, 'challenge', account, challenge, lookup, nowMs);
  // The exact bytes the client signs: the core's domain prefix, then the text of recoveryProofMessage.
  const message = ['rightpass-recovery/1', account, lookup, challenge, new URL(req.url).origin, String(taken?.expiresAt ?? 0)].join('\n');
  const key = taken ? fromHex(taken.row.verifier, 32) : null;
  const ok = await verifyEd25519(key ?? DUMMY_KEY, encoder.encode(PROOF_DOMAIN + message), key ? signature : DUMMY_SIGNATURE);
  if (!taken || !key || ok !== true) return fail(env, account, prior, nowMs);
  return mintSession(env, account, taken.row.generation, nowMs);
}

async function webauthnSession(env: Env, req: Request, nowMs: number): Promise<Response> {
  await throttleIp(env, req, 'recovery', RECOVERY_IP_PER_MIN, nowMs);
  const { body, account } = accountOf(await readBounded(req, RECOVERY_SMALL_BODY_BYTES));
  const challenge = hex(body.challenge, 32, 'challenge');
  const a = body.assertion;
  const text = (k: string, max: number): string => {
    const v = isObject(a) ? a[k] : undefined;
    if (typeof v !== 'string' || v.length === 0 || v.length > max || !/^[A-Za-z0-9_-]+$/.test(v)) throw bad(`assertion.${k} is required`);
    return v;
  };
  const assertion = {
    id: text('id', 1024),
    clientDataJSON: text('clientDataJSON', 8192),
    authenticatorData: text('authenticatorData', 4096),
    signature: text('signature', 2048),
  };
  const prior = await gate(env, account, nowMs);

  const taken = await takeChallenge(env, 'webauthn', account, challenge, '', nowMs);
  if (!taken) return fail(env, account, prior, nowMs);
  const creds = JSON.parse(taken.row.webauthn) as StoredCredential[];
  const cred = creds.find((c) => c.id === assertion.id);
  const counter = cred ? await verifyAssertion(cred, challenge, assertion) : null;
  if (!cred || counter === null) return fail(env, account, prior, nowMs);

  cred.signCount = counter;
  await (await homeShard(env, appOf(env), account))
    .prepare('UPDATE v2_recovery SET webauthn = ?3 WHERE app = ?1 AND account_id = ?2')
    .bind(appOf(env), account, JSON.stringify(creds))
    .run();
  return mintSession(env, account, taken.row.generation, nowMs);
}

interface Session {
  id: string;
  accountId: string;
  generation: number;
  db: D1Database;
}

/** The recovery token of the request: an opaque bearer, looked up by hash. A sync token is not one. */
async function sessionOf(env: Env, req: Request, nowMs: number): Promise<Session> {
  const m = /^Bearer ([A-Za-z0-9._~+/=-]{16,2048})$/.exec(req.headers.get('authorization') ?? '');
  if (!m) throw new HttpError(401, 'missing_token', 'recovery token required');
  const id = await sha256Hex(`rightpass-recovery-session|${m[1]}`);
  const db = await shardOf(env, 'recovery-token', id);
  const row = await db
    .prepare("SELECT account_id, generation FROM v2_recovery_tokens WHERE id = ?1 AND kind = 'session' AND app = ?2 AND expires_at > ?3")
    .bind(id, appOf(env), nowMs)
    .first<{ account_id: string; generation: number }>();
  if (!row) throw new HttpError(401, 'invalid_token', 'recovery session is not valid');
  return { id, accountId: row.account_id, generation: row.generation, db };
}

async function bundle(env: Env, req: Request, nowMs: number): Promise<Response> {
  await throttleIp(env, req, 'recovery_bundle', RECOVERY_IP_PER_MIN, nowMs);
  const session = await sessionOf(env, req, nowMs);
  const db = await homeShard(env, appOf(env), session.accountId);
  const [rec, roster] = await db.batch([
    db.prepare(ROW_SQL).bind(appOf(env), session.accountId),
    db
      .prepare('SELECT entry FROM v2_roster WHERE app = ?1 AND account_id = ?2 ORDER BY seq ASC LIMIT ?3')
      .bind(appOf(env), session.accountId, MAX_ROSTER_ENTRIES),
  ]);
  const row = rec!.results[0] as RecoveryRow | undefined;
  // A session of an older generation was issued before a code use was consumed: it is over.
  if (!row || row.state !== 'active' || row.generation !== session.generation) throw new HttpError(401, 'invalid_token', 'recovery session is not valid');
  const entries = (roster!.results as unknown as { entry: string }[]).map((r) => r.entry);
  if (row.meta.length + row.statements.length + entries.reduce((n, e) => n + e.length + 1, 0) > RECOVERY_BUNDLE_MAX_CHARS) {
    throw new HttpError(413, 'bundle_too_large', 'recovery bundle is too large');
  }
  return json({
    meta: JSON.parse(row.meta) as unknown,
    roster: entries.map((e) => JSON.parse(e) as unknown),
    generation: row.generation,
    statements: JSON.parse(row.statements) as unknown,
  });
}

async function enroll(env: Env, req: Request, nowMs: number): Promise<Response> {
  await throttleIp(env, req, 'recovery_enroll', RECOVERY_IP_PER_MIN, nowMs);
  const session = await sessionOf(env, req, nowMs);
  const body = await readBounded(req, RECOVERY_ENROLL_BYTES);
  if (!isObject(body) || !isObject(body.entry) || !isObject(body.statement)) throw bad('body must be {"entry", "statement", "newVerifier"}');
  const newVerifier = hex(body.newVerifier, 32, 'newVerifier');
  const statementJson = JSON.stringify(body.statement);
  if (statementJson.length > RECOVERY_STATEMENT_BYTES) throw new HttpError(413, 'body_too_large', 'statement too large');

  const account = session.accountId;
  const db = await homeShard(env, appOf(env), account);
  const row = await db.prepare(ROW_SQL).bind(appOf(env), account).first<RecoveryRow>();
  if (!row || row.state !== 'active' || row.generation !== session.generation) throw new HttpError(403, 'recovery_consumed', 'this recovery code was already used');
  if (newVerifier === row.verifier) throw new HttpError(422, 'verifier_reused', 'enrolling needs a new verifier');
  if ((JSON.parse(row.statements) as unknown[]).length >= RECOVERY_MAX_STATEMENTS) {
    throw new HttpError(409, 'recovery_history_full', 'too many recoveries on record; register again from a signed-in device');
  }

  // Claim first: of two racing enrols exactly one changes the row. A refusal below releases the claim; a crash after
  // the claim leaves it claimed, which fails closed (no sign-in until a signed-in device registers a verifier again).
  const claim = await db
    .prepare(
      `UPDATE v2_recovery SET state = 'claimed', claimed_at = ?3 WHERE app = ?1 AND account_id = ?2 AND generation = ?4 AND state = 'active' RETURNING generation`,
    )
    .bind(appOf(env), account, nowMs, session.generation)
    .all();
  if (claim.results.length === 0) throw new HttpError(403, 'recovery_consumed', 'this recovery code was already used');

  let outcome: string;
  try {
    // The roster entry goes through the same checks as any other append (chain, signer, keys, signatures).
    outcome = (await appendRoster(env, { app: appOf(env), accountId: account, iat: 0 }, { entry: body.entry }, nowMs)).outcome;
  } catch (e) {
    await db
      .prepare(
        `UPDATE v2_recovery SET state = 'active', claimed_at = NULL WHERE app = ?1 AND account_id = ?2 AND generation = ?3 AND state = 'claimed' AND claimed_at = ?4`,
      )
      .bind(appOf(env), account, session.generation, nowMs)
      .run()
      .catch(() => undefined);
    throw e;
  }

  const done = await db
    .prepare(
      `UPDATE v2_recovery SET verifier = ?3, generation = generation + 1, state = 'active', claimed_at = NULL,
         statements = json_insert(statements, '$[#]', json(?4)), updated_at = ?5
       WHERE app = ?1 AND account_id = ?2 AND generation = ?6 AND state = 'claimed' RETURNING generation`,
    )
    .bind(appOf(env), account, newVerifier, statementJson, nowMs, session.generation)
    .all<{ generation: number }>();
  await session.db.prepare('DELETE FROM v2_recovery_tokens WHERE id = ?1').bind(session.id).run();
  const generation = done.results[0]?.generation ?? session.generation + 1;
  event('sync.v2.recovery_enrolled', { outcome, generation });
  return json({ outcome, generation }, 201);
}

function credentialsOf(raw: unknown): Promise<StoredCredential[]> {
  const list: unknown[] = raw === undefined ? [] : Array.isArray(raw) ? raw : [null];
  if (list.length > RECOVERY_MAX_WEBAUTHN) throw bad(`at most ${RECOVERY_MAX_WEBAUTHN} authenticators`);
  return Promise.all(
    list.map(async (c): Promise<StoredCredential> => {
      if (!isObject(c)) throw bad('webauthn entries must be objects');
      const { id, publicKey, alg, rpId, origin } = c;
      const b64 = (v: unknown, max: number): v is string => typeof v === 'string' && v.length > 0 && v.length <= max && /^[A-Za-z0-9_-]+$/.test(v);
      if (!b64(id, 1024) || !b64(publicKey, 1024)) throw bad('webauthn id and publicKey must be base64url');
      if (alg !== -7 && alg !== -257) throw bad('webauthn alg must be -7 (ES256) or -257 (RS256)');
      if (typeof rpId !== 'string' || !/^[a-z0-9]([a-z0-9.-]{0,251}[a-z0-9])?$/.test(rpId)) throw bad('webauthn rpId must be a host name');
      if (typeof origin !== 'string' || !/^https:\/\/[a-z0-9.-]{1,253}(:\d{1,5})?$/.test(origin)) throw bad('webauthn origin must be an https origin');
      const host = origin.slice('https://'.length).replace(/:\d+$/, '');
      if (host !== rpId && !host.endsWith(`.${rpId}`)) throw bad('webauthn rpId must be the origin host or a parent domain of it');
      const spki = decodeBase64Url(publicKey);
      if (!spki || !(await importable(alg, spki))) throw bad('webauthn publicKey is not a usable key for alg');
      return { id, publicKey, alg, rpId, origin, signCount: 0 };
    }),
  );
}

/**
 * POST /v2/recovery/register: a signed-in device (sync token) sets the verifier, the vault header and the authenticator
 * keys. Generation may stay or rise by at most RECOVERY_MAX_STEP, never fall. Registering again also clears a stuck
 * `claimed` state: a browser that has just recovered does so with the new code's verifier.
 */
async function register(env: Env, req: Request, nowMs: number): Promise<Response> {
  const principal = await authenticate(req, env, nowMs);
  const body = await readBounded(req, RECOVERY_REGISTER_BYTES);
  await admit(env, principal, 1, nowMs, { deviceOnly: true });
  if (principal.app !== appOf(env)) throw new HttpError(403, 'app_not_allowed', 'recovery is for RightPass accounts');
  if (!isObject(body) || !isObject(body.meta)) throw bad('body must be {"verifier", "meta", "generation"}');
  const verifier = hex(body.verifier, 32, 'verifier');
  const generation = body.generation;
  if (typeof generation !== 'number' || !Number.isSafeInteger(generation) || generation < 0) throw bad('generation must be a non-negative integer');
  const meta = JSON.stringify(body.meta);
  if (meta.length > RECOVERY_META_BYTES) throw new HttpError(413, 'body_too_large', 'meta too large');
  // Absent `webauthn` keeps the stored authenticators (a desktop rotating the code has none to send); `[]` clears them.
  const replaceWebauthn = body.webauthn !== undefined;
  const webauthn = JSON.stringify(await credentialsOf(body.webauthn));

  const db = await homeShard(env, appOf(env), principal.accountId);
  // A generation never falls, so a device that sent the highest number there is would end recovery for good.
  const held = await db.prepare('SELECT generation FROM v2_recovery WHERE app = ?1 AND account_id = ?2').bind(appOf(env), principal.accountId).first<{ generation: number }>();
  if (generation > (held?.generation ?? 0) + RECOVERY_MAX_STEP) throw new HttpError(422, 'generation_too_high', 'generation is too far above the stored one');
  const res = await db
    .prepare(
      `INSERT INTO v2_recovery (app, account_id, verifier, generation, state, meta, webauthn, updated_at) VALUES (?1, ?2, ?3, ?4, 'active', ?5, ?6, ?7)
       ON CONFLICT (app, account_id) DO UPDATE SET verifier = excluded.verifier, generation = excluded.generation, state = 'active',
         claimed_at = NULL, meta = excluded.meta, webauthn = CASE WHEN ?8 = 1 THEN excluded.webauthn ELSE v2_recovery.webauthn END, updated_at = excluded.updated_at
       WHERE excluded.generation >= v2_recovery.generation RETURNING generation`,
    )
    .bind(appOf(env), principal.accountId, verifier, generation, meta, webauthn, nowMs, replaceWebauthn ? 1 : 0)
    .all<{ generation: number }>();
  if (res.results.length === 0) throw new HttpError(409, 'generation_regressed', 'generation is below the stored one');
  event('sync.v2.recovery_registered', { generation });
  return json({ generation });
}
