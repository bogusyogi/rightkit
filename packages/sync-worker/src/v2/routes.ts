import { authenticate } from '../auth.js';
import { config, type Env } from '../env.js';
import { admit } from '../guard.js';
import { HttpError, isObject, json, readJson } from '../http.js';
import { putCheckpoint, listCheckpoints } from './checkpoints.js';
import { assertDevWriteHost } from './dev-host.js';
import { routeDevice } from './device.js';
import { ed25519Available } from './ed25519.js';
import { routeFiles } from './files.js';
import { MAX_OP_CIPHERTEXT_BYTES, MAX_PUSH_CIPHERTEXT_BYTES, PROTOCOL_V2 } from './limits.js';
import { pullLog, pushLog } from './log.js';
import { routeOwner } from './owner.js';
import { routePair } from './pair.js';
import { routeRecovery } from './recovery.js';
import { appendRoster, listRoster } from './roster.js';

function method(req: Request, ...allowed: string[]): void {
  if (!allowed.includes(req.method)) {
    throw new HttpError(405, 'method_not_allowed', `use ${allowed.join(' or ')}`);
  }
}

/** True for every path this module owns. */
export function isV2Path(path: string): boolean {
  return (
    path === '/v2/sync' ||
    path.startsWith('/v2/sync/') ||
    path.startsWith('/v2/owner/') ||
    path.startsWith('/v2/pair/') ||
    path.startsWith('/v2/recovery/') ||
    path.startsWith('/v2/device/') ||
    path === '/v2/files' ||
    path.startsWith('/v2/files/')
  );
}

/**
 * Routes under /v2/sync. Same bearer token, same admission (erase marker and per-account rate window) as /v1;
 * `app` and the account come only from the token, and every query is keyed by both, so a caller can only ever
 * touch its own account's roster, log and checkpoints.
 *
 *   GET  /v2/sync/health                      unauthenticated: {ok, protocol, limits, signature_verify}
 *   GET  /v2/sync/roster?after=&limit=        roster entries, in order
 *   POST /v2/sync/roster                      {entry}: append one roster entry
 *   GET  /v2/sync/log?after=&limit=&device=   operations after a cursor, gap-free, with chain links and floors
 *   POST /v2/sync/log/push                    {ops:[{seq, prev, op}]}: append to the hash chain
 *   GET  /v2/sync/checkpoints                 newest checkpoint and floor of each device
 *   POST /v2/sync/checkpoints                 {checkpoint}: acknowledge a log position
 *   /v2/files, /v2/files/{id}                 sealed attachments (files.ts)
 *
 * /v2/pair/* (pairing mailboxes, pair.ts), /v2/device/* (device sign-in, device.ts) and /v2/recovery/* (recovery
 * sign-in, recovery.ts) are dispatched first. They
 * have no sync token for the new or recovering device, so they carry their own credentials (an invitation secret, a
 * recovery proof, a recovery token), per-address and per-account limits and body size limits.
 */
export async function assertEd25519ForWrite(
  env: Env,
  isAvailable: () => Promise<boolean> = ed25519Available,
): Promise<void> {
  if (config(env).requireEd25519 && !(await isAvailable())) {
    throw new HttpError(503, 'ed25519_unavailable', 'runtime Ed25519 signature verification is required');
  }
}

async function requireEd25519IfConfigured(env: Env): Promise<void> {
  await assertEd25519ForWrite(env);
}

export async function routeV2(req: Request, env: Env, path: string, url: URL, nowMs: number): Promise<Response> {
  // Every v2 write (pairing, recovery, sync, owner claim) is refused on a non-loopback host while signatures are only recorded.
  if (req.method !== 'GET') assertDevWriteHost(env, url);
  if (path.startsWith('/v2/owner/')) return routeOwner(req, env, path, nowMs);
  if (path.startsWith('/v2/pair/')) return routePair(req, env, path, url, nowMs);
  if (path.startsWith('/v2/device/')) return routeDevice(req, env, path, nowMs);
  if (path.startsWith('/v2/recovery/')) return routeRecovery(req, env, path, url, nowMs);

  if (path === '/v2/files' || path.startsWith('/v2/files/')) {
    const principal = await authenticate(req, env, nowMs);
    await admit(env, principal, 1, nowMs, { deviceOnly: true });
    return routeFiles(req, env, principal, path);
  }

  if (path === '/v2/sync/health') {
    method(req, 'GET');
    return json({
      ok: true,
      protocol: PROTOCOL_V2,
      max_push_ops: config(env).maxSaveRecords,
      max_op_ciphertext_bytes: MAX_OP_CIPHERTEXT_BYTES,
      max_push_ciphertext_bytes: MAX_PUSH_CIPHERTEXT_BYTES,
      // A runtime without Ed25519 refuses writes with `503 ed25519_unavailable` by default, and signatures are only recorded when `REQUIRE_ED25519=false`.
      signature_verify: await ed25519Available(),
    });
  }

  switch (path) {
    case '/v2/sync/roster': {
      method(req, 'GET', 'POST');
      const principal = await authenticate(req, env, nowMs);
      if (req.method === 'GET') {
        await admit(env, principal, 1, nowMs);
        return json(await listRoster(env, principal, url.searchParams.get('after'), url.searchParams.get('limit')));
      }
      await requireEd25519IfConfigured(env);
      const body = await readJson(req);
      await admit(env, principal, 1, nowMs);
      return json(await appendRoster(env, principal, body, nowMs));
    }
    case '/v2/sync/log': {
      method(req, 'GET');
      const principal = await authenticate(req, env, nowMs);
      await admit(env, principal, 1, nowMs);
      return json(
        await pullLog(env, principal, url.searchParams.get('after'), url.searchParams.get('limit'), url.searchParams.get('device')),
      );
    }
    case '/v2/sync/log/push': {
      method(req, 'POST');
      const principal = await authenticate(req, env, nowMs);
      await requireEd25519IfConfigured(env);
      const body = await readJson(req);
      const count = isObject(body) && Array.isArray(body.ops) ? Math.min(body.ops.length, config(env).maxSaveRecords) : 1;
      await admit(env, principal, Math.max(1, count), nowMs);
      return json(await pushLog(env, principal, body, nowMs));
    }
    case '/v2/sync/checkpoints': {
      method(req, 'GET', 'POST');
      const principal = await authenticate(req, env, nowMs);
      if (req.method === 'GET') {
        await admit(env, principal, 1, nowMs);
        return json(await listCheckpoints(env, principal));
      }
      await requireEd25519IfConfigured(env);
      const body = await readJson(req);
      await admit(env, principal, 1, nowMs);
      return json(await putCheckpoint(env, principal, body, nowMs));
    }
    default:
      throw new HttpError(404, 'not_found', 'unknown route');
  }
}
