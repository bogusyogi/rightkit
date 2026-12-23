import test from 'node:test';
import assert from 'node:assert/strict';

import { config } from '../dist/env.js';
import { ed25519Available, verifyEd25519 } from '../dist/v2/ed25519.js';
import { assertEd25519ForWrite } from '../dist/v2/routes.js';

function fakeEnv(overrides = {}) {
  return {
    DB: {},
    BLOBS: {},
    AUTH_SECRET: 'test-secret',
    ...overrides,
  };
}

test('requireEd25519 defaults to true and fails closed with HTTP 503 when unavailable', async () => {
  assert.equal(config(fakeEnv()).requireEd25519, true);
  await assert.rejects(
    () => assertEd25519ForWrite(fakeEnv(), async () => false),
    (err) => err && err.status === 503 && err.code === 'ed25519_unavailable',
  );
});

test('requireEd25519=true fails closed with HTTP 503 when unavailable', async () => {
  await assert.rejects(
    () => assertEd25519ForWrite(fakeEnv({ REQUIRE_ED25519: 'true' }), async () => false),
    (err) => err && err.status === 503 && err.code === 'ed25519_unavailable',
  );
});

test('requireEd25519=false allows dev-only override when unavailable', async () => {
  assert.equal(config(fakeEnv({ REQUIRE_ED25519: 'false' })).requireEd25519, false);
  await assert.doesNotReject(() => assertEd25519ForWrite(fakeEnv({ REQUIRE_ED25519: 'false' }), async () => false));
});

test('available Ed25519 runtime accepts valid signatures and rejects forged or malformed ones', async () => {
  const available = await ed25519Available();
  assert.equal(available, true, 'Node/Workers runtime must support Ed25519 WebCrypto');
  await assert.doesNotReject(() => assertEd25519ForWrite(fakeEnv(), async () => true));

  const pair = await crypto.subtle.generateKey({ name: 'Ed25519' }, true, ['sign', 'verify']);
  const pub = new Uint8Array(await crypto.subtle.exportKey('raw', pair.publicKey));
  const msg = new TextEncoder().encode('rightkit-sync-roster-entry-v2');
  const sig = new Uint8Array(await crypto.subtle.sign({ name: 'Ed25519' }, pair.privateKey, msg));

  assert.equal(await verifyEd25519(pub, msg, sig), true);

  // Forged signature (bit flip) must be rejected.
  const badSig = new Uint8Array(sig);
  badSig[0] ^= 0xff;
  assert.equal(await verifyEd25519(pub, msg, badSig), false);

  // Altered message must be rejected.
  const forgedMsg = new TextEncoder().encode('rightkit-sync-roster-entry-v2-tampered');
  assert.equal(await verifyEd25519(pub, forgedMsg, sig), false);

  // Truncated key or signature must be rejected.
  assert.equal(await verifyEd25519(pub.slice(0, 16), msg, sig), false);
  assert.equal(await verifyEd25519(pub, msg, sig.slice(0, 32)), false);
});
