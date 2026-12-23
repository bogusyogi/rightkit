// Shared client for the /v1 tests. Not a test file (it does not end in .test.mjs). Synthetic data only.
import assert from 'node:assert/strict';
import { shardBinding, shardCount, shardIndex } from '../../dist/shards.js';
import { bytes, SECRET, startHarness } from './harness.mjs';

export const Z = 'transcripts';
export const CONFIRM = { 'x-rightkit-confirm': 'erase-account' };
/** A new one for each run: the key being rotated out. */
export const PREVIOUS_SECRET = Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString('hex');

/** The Worker settings the /v1 assertions are written against. */
const SOURCE = {
  SYNC_JWT_SECRET_PREVIOUS: PREVIOUS_SECRET,
  ALLOWED_APPS: 'heardright,otherapp',
  RATE_LIMIT_PER_MINUTE: '25',
  ACCOUNT_STORAGE_CAP_BYTES: '300000',
  TOMBSTONE_COMPACT_DAYS: '90',
  BLOB_SPILL_BYTES: '65536',
  CF_PLAN: 'free',
};

export function b64(data) {
  return Buffer.from(typeof data === 'string' ? bytes(data) : data).toString('base64');
}

export function rec(name, extra = {}) {
  return { name, type: 'Transcript', updated_at: 1_000, enc: b64(`cipher:${name}`), ...extra };
}

/** Every key of `expected` is in `actual` with that value; nested objects the same way, everything else exactly. */
export function match(actual, expected) {
  if (expected !== null && typeof expected === 'object' && !Array.isArray(expected)) {
    assert.ok(actual !== null && typeof actual === 'object', `expected an object, got ${actual}`);
    for (const [key, value] of Object.entries(expected)) {
      assert.ok(key in actual, `missing key ${key}`);
      match(actual[key], value);
    }
  } else {
    assert.deepStrictEqual(actual, expected);
  }
}

/** A four-shard self-hosted server, a /v1 client factory and the shard helpers. */
export async function startV1(t) {
  const h = await startHarness(t, { shardCount: 4, source: SOURCE });
  const shardOf = (account, app = 'heardright') => shardIndex(app, account, shardCount(h.env));

  async function client({ sub, app = 'heardright', secret = SECRET, iatOffset = 0 }) {
    const token = await h.token(sub, app, { secret, iatOffsetS: iatOffset });
    const call = async (method, path, body, headers) => {
      const res = await h.call(method, path, { token, body, headers });
      return { status: res.status, body: res.json, headers: res.headers };
    };
    return {
      token,
      call,
      async prepare(zone = Z) {
        const r = await call('POST', `/v1/sync/zones/${zone}`);
        assert.equal(r.status, 200, 'prepare failed');
      },
      async save(zone, policy, records) {
        const r = await call('POST', `/v1/sync/zones/${zone}/save`, { policy, records });
        assert.equal(r.status, 200, `save failed: ${JSON.stringify(r.body)}`);
        return r.body;
      },
      async changes(zone, since, limit) {
        const q = new URLSearchParams();
        if (since !== undefined) q.set('since', String(since));
        if (limit !== undefined) q.set('limit', String(limit));
        const r = await call('GET', `/v1/sync/zones/${zone}/changes?${q}`);
        return { status: r.status, body: r.body };
      },
    };
  }

  return {
    h,
    env: h.env,
    client,
    shardOf,
    /** The shard database that holds this tenant, resolved through the production routing function. */
    dbOf: async (account, app = 'heardright') => shardBinding(h.env, await shardOf(account, app)),
  };
}
