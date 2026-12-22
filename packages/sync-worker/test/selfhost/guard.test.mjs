import test from 'node:test';
import assert from 'node:assert/strict';
import { request } from 'node:http';
import { ConfigRefused, readSelfHostConfig } from '../../dist/selfhost/config.js';
import { startHarness } from './harness.mjs';

const SECRET = 'g'.repeat(40);
const base = {
  SELFHOST_DATA_DIR: '/synthetic/data',
  SELFHOST_PUBLIC_ORIGIN: 'https://sync.example.org',
  SYNC_JWT_SECRET: SECRET,
  ALLOWED_APPS: 'rightpass',
};

test('the self-hosted config binds to loopback by default and refuses unsafe settings', () => {
  const cfg = readSelfHostConfig(base, 'migrations');
  assert.equal(cfg.host, '127.0.0.1');
  assert.equal(cfg.port, 8787);
  assert.equal(cfg.shardCount, 1);
  assert.equal(cfg.compactEveryMs, 24 * 3600 * 1000);
  assert.equal(cfg.publicOrigin, 'https://sync.example.org');

  // Development signatures may only be used with a loopback origin.
  assert.throws(() => readSelfHostConfig({ ...base, REQUIRE_ED25519: 'false' }, 'm'), ConfigRefused);
  const dev = readSelfHostConfig({ ...base, SELFHOST_PUBLIC_ORIGIN: 'http://127.0.0.1:8787', REQUIRE_ED25519: 'FALSE' }, 'm');
  assert.equal(dev.publicOrigin, 'http://127.0.0.1:8787');

  // Plain http is refused for anything but loopback; a path, a short secret or no allowed app is refused.
  assert.throws(() => readSelfHostConfig({ ...base, SELFHOST_PUBLIC_ORIGIN: 'http://sync.example.org' }, 'm'), ConfigRefused);
  assert.throws(() => readSelfHostConfig({ ...base, SELFHOST_PUBLIC_ORIGIN: 'https://sync.example.org/v2' }, 'm'), ConfigRefused);
  assert.throws(() => readSelfHostConfig({ ...base, SYNC_JWT_SECRET: 'short' }, 'm'), ConfigRefused);
  assert.throws(() => readSelfHostConfig({ ...base, ALLOWED_APPS: '' }, 'm'), ConfigRefused);
  assert.throws(() => readSelfHostConfig({ ...base, SHARD_COUNT: '65' }, 'm'), ConfigRefused);
  assert.throws(() => readSelfHostConfig({ ...base, SELFHOST_PORT: '70000' }, 'm'), ConfigRefused);
});

test('REQUIRE_ED25519=false refuses a bind address that is not loopback, and accepts loopback', () => {
  const dev = { ...base, SELFHOST_PUBLIC_ORIGIN: 'http://127.0.0.1:8787', REQUIRE_ED25519: 'false' };
  assert.throws(() => readSelfHostConfig({ ...dev, SELFHOST_HOST: '0.0.0.0' }, 'm'), ConfigRefused);
  assert.throws(() => readSelfHostConfig({ ...dev, SELFHOST_HOST: '192.168.1.20' }, 'm'), ConfigRefused);
  assert.throws(() => readSelfHostConfig({ ...dev, SELFHOST_HOST: '::' }, 'm'), ConfigRefused);
  assert.equal(readSelfHostConfig({ ...dev, SELFHOST_HOST: '::1' }, 'm').host, '::1');
  assert.equal(readSelfHostConfig({ ...dev, SELFHOST_HOST: 'localhost' }, 'm').host, 'localhost');
  // With Ed25519 required, the bind address is the operator's choice (the TLS proxy may be on another interface).
  assert.equal(readSelfHostConfig({ ...base, SELFHOST_HOST: '0.0.0.0' }, 'm').host, '0.0.0.0');
});

test('an absolute-form request target cannot move the origin the Worker sees', async (t) => {
  const h = await startHarness(t, { source: { REQUIRE_ED25519: 'false' }, publicOrigin: 'https://sync.example.org' });
  const token = await h.token('gina');
  const port = Number(new URL(h.base).port);
  const res = await new Promise((resolve, reject) => {
    const req = request(
      {
        host: '127.0.0.1',
        port,
        method: 'POST',
        path: 'http://127.0.0.1:8787/v2/sync/roster',
        headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
      },
      (r) => {
        const chunks = [];
        r.on('data', (c) => chunks.push(c));
        r.on('end', () => resolve({ status: r.statusCode, text: Buffer.concat(chunks).toString('utf8') }));
      },
    );
    req.on('error', reject);
    req.end(JSON.stringify({ entry: {} }));
  });
  // The loopback origin in the target is ignored: the dev-host guard sees the configured public origin and refuses.
  assert.equal(res.status, 503);
  assert.match(res.text, /dev_signatures_refused/);
});

test('a refusal names the setting and never the secret', () => {
  try {
    readSelfHostConfig({ ...base, SYNC_JWT_SECRET: 'short-secret-value' }, 'm');
    assert.fail('expected a refusal');
  } catch (e) {
    assert.ok(e instanceof ConfigRefused);
    assert.match(e.message, /SYNC_JWT_SECRET/);
    assert.doesNotMatch(e.message, /short-secret-value/);
  }
});

test('with REQUIRE_ED25519=false, v2 writes are refused on a public origin, and reads still answer', async (t) => {
  const h = await startHarness(t, { source: { REQUIRE_ED25519: 'false' }, publicOrigin: 'https://sync.example.org' });
  const token = await h.token('gina');
  let res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: {} } });
  assert.equal(res.status, 503);
  assert.equal(res.json.error.code, 'dev_signatures_refused');
  res = await h.call('POST', '/v2/recovery/challenge', { body: { account: 'gina', lookup: '0'.repeat(64) } });
  assert.equal(res.status, 503);
  assert.equal(res.json.error.code, 'dev_signatures_refused');
  res = await h.call('GET', '/v2/sync/health');
  assert.equal(res.status, 200);
  assert.equal(res.json.ok, true);
});

test('with REQUIRE_ED25519=false on a loopback origin, v2 writes reach their handler', async (t) => {
  const h = await startHarness(t, { source: { REQUIRE_ED25519: 'false' }, publicOrigin: 'http://127.0.0.1:8787' });
  const token = await h.token('gina');
  const res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: {} } });
  assert.equal(res.status, 400);
  assert.equal(res.json.error.code, 'bad_entry');
});
