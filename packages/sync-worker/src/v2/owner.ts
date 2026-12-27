import { config, type Env } from '../env.js';
import { event, HttpError, isObject, json } from '../http.js';
import { shardBinding } from '../shards.js';
import { deriveDeviceId, equalBytes, sha256, toHex } from './codec.js';
import { mintDeviceToken } from './device.js';
import { ed25519Available, verifyEd25519 } from './ed25519.js';
import { CLAIM_IP_PER_MIN, DEVICE_SESSION_TTL_S, MAX_ROSTER_ENTRY_BYTES, ZERO_HASH_HEX } from './limits.js';
import { readBounded, throttleIp } from './public.js';
import { entryHash, entrySigningBytes, parseEntry } from './roster.js';

/**
 * First-owner enrolment claim for a fresh single-owner deployment (`DEPLOYMENT_MODE=single-owner`).
 *
 *   POST /v2/owner/claim
 *   Authorization: Claim <ENROLMENT_CLAIM_SECRET>
 *   Body: { app?: string, entry: <RosterEntry seq=1 self-enrolment> }
 *
 * Security invariants:
 * - Enabled only when `DEPLOYMENT_MODE=single-owner`; multi-tenant deployments answer 404.
 * - Fails closed (`503 claim_not_configured`) if `ENROLMENT_CLAIM_SECRET` is missing or shorter than 32 characters.
 * - Compares SHA-256 digests of the presented claim secret and `ENROLMENT_CLAIM_SECRET` in constant time BEFORE
 *   inspecting claim state, returning a uniform `401 claim_refused` on any missing/wrong credential.
 * - Validates and verifies the Ed25519 self-signed root `RosterEntry` (`seq=1`) before touching storage.
 * - Atomically inserts the singleton row (`singleton = 1`) into `v2_deployment_owner` together with the root roster
 *   entry and root device row in one D1 batch.
 * - Strictly one-time: once `v2_deployment_owner` holds a row, any further claim attempt returns
 *   `409 deployment_already_claimed` and never mints a token or mutates state. Enrolled devices subsequently
 *   authenticate via `/v2/device/challenge` + `/v2/device/session` using their Ed25519 device key.
 */

const ACCOUNT_ID = /^[A-Za-z0-9._:@-]{1,128}$/;
const MIN_CLAIM_SECRET_LEN = 32;
const encoder = new TextEncoder();

function refused(code: string, message: string): HttpError {
  return new HttpError(422, code, message);
}

async function verifyClaimSecret(req: Request, env: Env): Promise<void> {
  const configured = env.ENROLMENT_CLAIM_SECRET ?? '';
  if (configured.length < MIN_CLAIM_SECRET_LEN) {
    throw new HttpError(503, 'claim_not_configured', 'enrolment claim secret is not configured on this deployment');
  }
  const header = req.headers.get('authorization') ?? '';
  const match = /^Claim ([A-Za-z0-9._~+/=-]{16,512})$/.exec(header);
  if (!match) {
    throw new HttpError(401, 'claim_refused', 'valid claim secret required');
  }
  const [givenHash, expectedHash] = await Promise.all([
    sha256(encoder.encode(match[1]!)),
    sha256(encoder.encode(configured)),
  ]);
  if (!equalBytes(givenHash, expectedHash)) {
    throw new HttpError(401, 'claim_refused', 'valid claim secret required');
  }
}

export async function routeOwner(req: Request, env: Env, path: string, nowMs: number): Promise<Response> {
  const cfg = config(env);
  if (cfg.deploymentMode !== 'single-owner') {
    throw new HttpError(404, 'not_found', 'unknown route');
  }
  if (path !== '/v2/owner/claim') {
    throw new HttpError(404, 'not_found', 'unknown route');
  }
  if (req.method !== 'POST') {
    throw new HttpError(405, 'method_not_allowed', 'use POST');
  }

  await throttleIp(env, req, 'owner_claim', CLAIM_IP_PER_MIN, nowMs);
  await verifyClaimSecret(req, env);

  if (cfg.requireEd25519 && !(await ed25519Available())) {
    throw new HttpError(503, 'ed25519_unavailable', 'runtime Ed25519 signature verification is required');
  }

  const body = await readBounded(req, MAX_ROSTER_ENTRY_BYTES + 1024);
  if (!isObject(body) || !isObject(body.entry)) {
    throw new HttpError(400, 'bad_request', 'body must be {"entry": {...}}');
  }
  const app = body.app === undefined ? cfg.recoveryApp : typeof body.app === 'string' ? body.app.trim() : '';
  if (!app || !cfg.allowedApps.has(app)) {
    throw new HttpError(403, 'app_not_allowed', 'app is not enabled on this deployment');
  }

  const entryJson = JSON.stringify(body.entry);
  if (entryJson.length > MAX_ROSTER_ENTRY_BYTES) {
    throw new HttpError(413, 'body_too_large', 'roster entry too large');
  }
  const e = parseEntry(body.entry);
  if (!ACCOUNT_ID.test(e.account)) {
    throw new HttpError(400, 'bad_entry', 'account must match [A-Za-z0-9._:@-]{1,128}');
  }
  if (cfg.ownerAccountId !== undefined && e.account !== cfg.ownerAccountId) {
    throw new HttpError(403, 'owner_mismatch', 'account does not match configured deployment owner');
  }
  if (
    e.seq !== 1 ||
    e.action !== 'Enroll' ||
    e.signer !== e.device ||
    e.pairing !== null ||
    e.subjectSignature.length !== 0 ||
    toHex(e.prevHash) !== ZERO_HASH_HEX ||
    e.logSeq !== 0 ||
    toHex(e.logLink) !== ZERO_HASH_HEX
  ) {
    throw refused('bad_root', 'the first entry must be a root self-enrolment at seq 1');
  }
  if ((await deriveDeviceId(e.signKey, e.encKey)) !== e.device) {
    throw refused('device_id_mismatch', 'device id does not match its keys');
  }

  const signed = entrySigningBytes(e);
  const ok = await verifyEd25519(e.signKey, signed, e.signature);
  if (ok === false) {
    throw refused('bad_signature', 'root device signature does not verify');
  }
  if (cfg.requireEd25519 && ok !== true) {
    throw new HttpError(503, 'ed25519_unavailable', 'runtime Ed25519 signature verification is required');
  }

  const hash = toHex(await entryHash(e));
  const db = shardBinding(env, 0);
  const sameOwner = `SELECT 1 FROM v2_deployment_owner WHERE singleton = 1 AND app = ?1 AND account_id = ?2 AND root_device = ?3`;
  const sameRoot = `SELECT 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = 1 AND hash = ?4`;

  const results = await db.batch([
    db
      .prepare(
        `INSERT INTO v2_deployment_owner (singleton, app, account_id, root_device, claimed_at)
         SELECT 1, ?1, ?2, ?3, ?4
         WHERE NOT EXISTS (SELECT 1 FROM v2_deployment_owner WHERE singleton = 1)
           AND NOT EXISTS (SELECT 1 FROM v2_roster)
           AND NOT EXISTS (SELECT 1 FROM v2_devices)
         ON CONFLICT (singleton) DO NOTHING
         RETURNING singleton`,
      )
      .bind(app, e.account, e.device, nowMs),
    db
      .prepare(
        `INSERT INTO v2_roster (app, account_id, seq, hash, prev_hash, action, device, signer, log_seq, entry, created_at)
         SELECT ?1, ?2, 1, ?4, ?5, 'Enroll', ?3, ?3, 0, ?6, ?7
         WHERE EXISTS (${sameOwner})
           AND NOT EXISTS (SELECT 1 FROM v2_roster WHERE app = ?1 AND account_id = ?2 AND seq = 1)
         ON CONFLICT DO NOTHING
         RETURNING seq`,
      )
      .bind(app, e.account, e.device, hash, ZERO_HASH_HEX, entryJson, nowMs),
    db
      .prepare(
        `INSERT INTO v2_devices (app, account_id, device, sign_key, enrolled_seq)
         SELECT ?1, ?2, ?3, ?5, 1
         WHERE EXISTS (${sameRoot})
         ON CONFLICT (app, account_id, device) DO NOTHING
         RETURNING device`,
      )
      .bind(app, e.account, e.device, hash, toHex(e.signKey)),
  ]);

  if (results[0]!.results.length === 0 || results[1]!.results.length === 0 || results[2]!.results.length === 0) {
    // Defense in depth: if the owner row landed without both roster and device rows, clear the partial owner row.
    if (results[0]!.results.length > 0) {
      await db
        .prepare('DELETE FROM v2_deployment_owner WHERE singleton = 1 AND app = ?1 AND account_id = ?2 AND root_device = ?3')
        .bind(app, e.account, e.device)
        .run();
    }
    throw new HttpError(409, 'deployment_already_claimed', 'deployment is already claimed; sign in with an enrolled device');
  }

  const token = await mintDeviceToken(env, app, e.account, e.device, Math.floor(nowMs / 1000));
  event('sync.v2.owner_claimed', { app, verified: ok === true });
  return json(
    {
      outcome: 'claimed',
      app,
      account: e.account,
      device: e.device,
      head_seq: 1,
      head_hash: hash,
      token,
      expiresIn: DEVICE_SESSION_TTL_S,
    },
    201,
  );
}
