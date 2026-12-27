import { config, RATE_WINDOW_MS, type Env } from './env.js';
import { event, HttpError } from './http.js';
import { shardFor } from './shards.js';
import type { Principal } from './auth.js';

export interface AdmitOptions {
  /**
   * The account erase. It stays callable after it revoked the caller's own token (retry after a partial failure), and once
   * the account has a device list it takes a device still on that list or a token minted for the erase: a device that was
   * revoked but kept a backend token must not be able to delete everything.
   */
  erase?: boolean;
  /**
   * Once the account has a device list, only a token one of its devices signed in for will do. A backend token names no
   * device, so a revoked device that kept one could go on using it for as long as it lasts.
   */
  deviceOnly?: boolean;
}

/**
 * Per-account admission: revocation check (tokens issued at or before an account erase)
 * and a fixed-window request budget. One D1 round trip (two statements, three when a device is checked) on the
 * account's shard, which holds the account's erase marker, device list and rate-limit counters. A token of a device
 * that has been revoked is refused here, on every route.
 * `cost` is 1 per request, or the record count for a save.
 */
export async function admit(
  env: Env,
  p: Principal,
  cost: number,
  nowMs: number,
  options: AdmitOptions = {},
): Promise<void> {
  const cfg = config(env);
  if (cfg.deploymentMode === 'single-owner' && cfg.ownerAccountId !== undefined && p.accountId !== cfg.ownerAccountId) {
    throw new HttpError(403, 'owner_mismatch', 'account is not the owner of this deployment');
  }
  const db = await shardFor(env, p);
  const windowStart = Math.floor(nowMs / RATE_WINDOW_MS) * RATE_WINDOW_MS;
  const statements: D1PreparedStatement[] = [
    db.prepare('SELECT erased_at FROM erased_accounts WHERE app = ?1 AND account_id = ?2').bind(p.app, p.accountId),
    db
      .prepare(
        `INSERT INTO rate_limits (app, account_id, window_start, count) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (app, account_id, window_start) DO UPDATE SET count = count + excluded.count
         RETURNING count`,
      )
      .bind(p.app, p.accountId, windowStart, cost),
  ];
  let deviceIdx = -1;
  if (p.device !== undefined || options.deviceOnly || options.erase) {
    deviceIdx = statements.length;
    statements.push(
      db
        .prepare(
          `SELECT COUNT(*) AS known, COALESCE(SUM(device = ?3 AND revoked_seq IS NULL), 0) AS active
           FROM v2_devices WHERE app = ?1 AND account_id = ?2`,
        )
        .bind(p.app, p.accountId, p.device ?? ''),
    );
  }
  let ownerIdx = -1;
  if (cfg.deploymentMode === 'single-owner') {
    ownerIdx = statements.length;
    statements.push(db.prepare('SELECT app, account_id FROM v2_deployment_owner WHERE singleton = 1'));
  }
  const results = await db.batch(statements);

  if (ownerIdx >= 0) {
    const owner = results[ownerIdx]!.results[0] as { app: string; account_id: string } | undefined;
    if (!owner) {
      throw new HttpError(403, 'deployment_unclaimed', 'this single-owner deployment must be claimed before use');
    }
    if (owner.app !== p.app || owner.account_id !== p.accountId) {
      throw new HttpError(403, 'owner_mismatch', 'account is not the owner of this deployment');
    }
  }

  const erased = (results[0]!.results[0] as { erased_at: number } | undefined)?.erased_at;
  if (p.erase && !options.erase) throw new HttpError(403, 'erase_only', 'this token only deletes the account');
  if (!options.erase && erased !== undefined && erased >= p.iat * 1000) {
    throw new HttpError(401, 'token_revoked', 'account was erased; sign in again');
  }

  const list = deviceIdx >= 0 ? (results[deviceIdx]?.results[0] as { known: number; active: number } | undefined) : undefined;
  if (list && options.erase) {
    // A retried erase may have removed the device list already; then nothing is left that a device could lose.
    const allowed = list.known === 0 ? p.device === undefined || erased !== undefined : p.erase === true || list.active > 0;
    if (!allowed) throw new HttpError(401, p.device === undefined ? 'erase_token_needed' : 'device_revoked', 'this token may not delete the account');
  } else if (list) {
    if (p.device !== undefined && list.active === 0) throw new HttpError(401, 'device_revoked', 'this device is not on the account');
    if (p.device === undefined && list.known > 0) throw new HttpError(401, 'device_token_needed', 'sign in with the device key');
  }

  const count = (results[1]!.results[0] as { count: number } | undefined)?.count ?? cost;
  if (count > cfg.rateLimitPerMinute) {
    const retryAfter = Math.max(1, Math.ceil((windowStart + RATE_WINDOW_MS - nowMs) / 1000));
    event('sync.rate_limited', { app: p.app, retry_after_s: retryAfter });
    throw new HttpError(429, 'rate_limited', 'too many requests', retryAfter);
  }
}
