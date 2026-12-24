// Shared harness for the self-hosted tests. Not a test file (it does not end in .test.mjs).
// Synthetic data only: the secret, accounts and bodies below are made up for the tests.
import { mkdtemp, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { openStore } from '../../dist/selfhost/wiring.js';
import { serve } from '../../dist/selfhost/server.js';

export const MIGRATIONS_DIR = fileURLToPath(new URL('../../migrations', import.meta.url));
export const T0 = Date.UTC(2026, 11, 22, 8, 0, 0);
export const DAY_MS = 24 * 3600 * 1000;
/** A new one for each run. */
export const SECRET = Buffer.from(crypto.getRandomValues(new Uint8Array(32))).toString('hex');
const encoder = new TextEncoder();
const decoder = new TextDecoder();

export function bytes(text) {
  return encoder.encode(text);
}

export function text(b64) {
  return decoder.decode(Buffer.from(b64, 'base64'));
}

export function b64Of(data) {
  return Buffer.from(data).toString('base64');
}

export function synth(n, seed = 7) {
  const out = new Uint8Array(n);
  for (let i = 0; i < n; i++) out[i] = (i * 31 + seed) & 0xff;
  return out;
}

export function toHex(data) {
  return Array.from(data, (b) => b.toString(16).padStart(2, '0')).join('');
}

export function concat(...parts) {
  const total = parts.reduce((n, p) => n + p.length, 0);
  const out = new Uint8Array(total);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

/** A v1 wire record with a text body (synthetic). */
export function recordOf(name, body, updatedAt = T0, extra = {}) {
  return { name, type: 'note', updated_at: updatedAt, enc: b64Of(bytes(body)), ...extra };
}

/**
 * Starts the self-hosted Worker on a fresh SQLite directory and an ephemeral loopback port.
 * By default `h.clock.now` moves time; with `realClock` the transport and clock are both real.
 */
export async function startHarness(t, { shardCount = 2, source = {}, publicOrigin = 'http://localhost:8787', realClock = false } = {}) {
  const clock = realClock ? { get now() { return Date.now(); } } : { now: T0 };
  if (!realClock) t.mock.method(Date, 'now', () => clock.now);
  const dir = await mkdtemp(join(tmpdir(), 'rk-sync-selfhost-'));
  let store;
  let running;

  async function start() {
    store = await openStore({
      source: { SYNC_JWT_SECRET: SECRET, ALLOWED_APPS: 'rightpass,heardright', BLOB_SPILL_BYTES: '64', ...source },
      dataDir: dir,
      migrationsDir: MIGRATIONS_DIR,
      shardCount,
      nowMs: clock.now,
    });
    running = await serve({
      env: store.env,
      host: '127.0.0.1',
      port: 0,
      publicOrigin,
      compactEveryMs: 86_400_000,
    });
  }

  async function stop() {
    try {
      await running?.close();
    } finally {
      running = undefined;
      const open = store;
      store = undefined;
      open?.close();
    }
  }

  t.after(async () => {
    try {
      await stop();
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  await start();
  const base = () => `http://127.0.0.1:${running.port}`;

  return {
    get base() { return base(); },
    clock,
    get store() { return store; },
    get env() { return store.env; },
    get running() { return running; },
    async restart() {
      await stop();
      await start();
    },
    /** A sync token for `account` in `app`, signed with the test secret, valid from the harness clock. */
    async token(account, app = 'rightpass', { secret = SECRET, iatOffsetS = 0, act } = {}) {
      const iat = Math.floor(clock.now / 1000) + iatOffsetS;
      const enc64 = (obj) => Buffer.from(JSON.stringify(obj)).toString('base64url');
      const head = enc64({ alg: 'HS256', typ: 'JWT' });
      const body = enc64({ sub: account, app, aud: 'rightkit-sync', scp: 'sync', iat, exp: iat + 3600, ...(act ? { act } : {}) });
      const key = await crypto.subtle.importKey('raw', bytes(secret), { name: 'HMAC', hash: 'SHA-256' }, false, ['sign']);
      const sig = new Uint8Array(await crypto.subtle.sign('HMAC', key, bytes(`${head}.${body}`)));
      return `${head}.${body}.${Buffer.from(sig).toString('base64url')}`;
    },
    /** One HTTP call. `json` is the parsed body (or the raw text when it is not JSON). */
    async call(method, path, { token, body, headers = {} } = {}) {
      const h = { ...headers };
      if (token !== undefined) h.authorization = `Bearer ${token}`;
      let payload;
      if (body !== undefined) {
        h['content-type'] = 'application/json';
        payload = JSON.stringify(body);
      }
      const res = await fetch(`${base()}${path}`, { method, headers: h, body: payload });
      const raw = await res.text();
      let json = null;
      if (raw !== '') {
        try {
          json = JSON.parse(raw);
        } catch {
          json = raw;
        }
      }
      return { status: res.status, headers: res.headers, json };
    },
    /** Count of the account's rows in `table` across every shard. */
    async countRows(table, account) {
      let n = 0;
      for (let i = 0; i < shardCount; i++) {
        const row = await store.env[`DB_${i}`].prepare(`SELECT COUNT(*) AS n FROM ${table} WHERE account_id = ?1`).bind(account).first();
        n += Number(row.n);
      }
      return n;
    },
  };
}
