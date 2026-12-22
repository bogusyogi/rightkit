// Device sign-in (/v2/device): an enrolled device gets a short sync token with its own key. Synthetic data only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { startHarness, toHex } from './harness.mjs';
import { Enc, hexToBytes, newDevice, rosterEntry, sha256, sign } from './v2-fixtures.mjs';

const ORIGIN = 'http://localhost:8787';

function signedBytes({ account, device, challenge, audience, expiresAt }) {
  return new Enc('rightkit-vault-sync/device-session/1')
    .str(account)
    .str(device)
    .bytes(hexToBytes(challenge))
    .str(audience)
    .u64(expiresAt)
    .finish();
}

test('the signed message is the one rightkit-vault-sync signs (session.rs, same vector)', async () => {
  const bytes = signedBytes({
    account: 'acct_1',
    device: '00112233445566778899aabbccddeeff',
    challenge: '07'.repeat(32),
    audience: 'https://sync.example.com',
    expiresAt: 1700000120000,
  });
  assert.equal(toHex(await sha256(bytes)), 'c86a44af2ad47c3f3ce984b0f20a5d85f9ecee434cbcaac235a4905773f586a0');
});

async function enrolled(h, account) {
  const root = await newDevice();
  const token = await h.token(account);
  const first = await rosterEntry({
    account, seq: 1, action: 'enroll', device: root.device, signKey: root.signKey, encKey: root.encKey,
    signer: root.device, signerPriv: root.privateKey,
  });
  const res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: first.json } });
  assert.ok(res.status < 300, JSON.stringify(res.json));
  return { root, token, first };
}

async function ask(h, account, device) {
  const res = await h.call('POST', '/v2/device/challenge', { body: { account, device } });
  assert.equal(res.status, 200, JSON.stringify(res.json));
  assert.equal(res.json.audience, ORIGIN);
  return res.json;
}

async function answer(h, account, dev, asked, change = {}) {
  const signature = await sign(dev.privateKey, signedBytes({ account, device: dev.device, ...asked, ...change }));
  return h.call('POST', '/v2/device/session', {
    body: { account, device: dev.device, challenge: asked.challenge, signature: toHex(signature) },
  });
}

function assertRefused(res) {
  assert.equal(res.status, 401);
  assert.equal(res.json.error.code, 'device_refused');
}

test('an enrolled device signs in once per challenge and its token works until it expires', async (t) => {
  const h = await startHarness(t);
  const { root } = await enrolled(h, 'dora');
  const asked = await ask(h, 'dora', root.device);
  const res = await answer(h, 'dora', root, asked);
  assert.equal(res.status, 200, JSON.stringify(res.json));
  assert.equal(res.json.expiresIn, 600);
  assert.equal((await h.call('GET', '/v2/sync/roster?after=0', { token: res.json.token })).status, 200);
  assertRefused(await answer(h, 'dora', root, asked));
  h.clock.now += 11 * 60_000;
  assert.equal((await h.call('GET', '/v2/sync/roster?after=0', { token: res.json.token })).status, 401);
});

test('a forged, expired, foreign or misdirected proof is refused the same way', async (t) => {
  const h = await startHarness(t);
  const { root } = await enrolled(h, 'dora');
  const other = await enrolled(h, 'evan');
  // Another server's origin in the signed message: a proof made for one server does not open another.
  assertRefused(await answer(h, 'dora', root, await ask(h, 'dora', root.device), { audience: 'https://other.example.com' }));
  // Another key under this device's id.
  const forged = { ...root, privateKey: other.root.privateKey };
  assertRefused(await answer(h, 'dora', forged, await ask(h, 'dora', root.device)));
  // A challenge of another account, and a device that is not on this account's roster.
  assertRefused(await answer(h, 'dora', root, await ask(h, 'evan', other.root.device)));
  assertRefused(await answer(h, 'dora', other.root, await ask(h, 'dora', other.root.device)));
  // An account that does not exist gets a challenge and the same refusal.
  assertRefused(await answer(h, 'nobody', root, await ask(h, 'nobody', root.device)));
  const late = await ask(h, 'dora', root.device);
  h.clock.now += 3 * 60_000;
  assertRefused(await answer(h, 'dora', root, late));
});

test('a revoked device cannot sign in', async (t) => {
  const h = await startHarness(t);
  const { root, token, first } = await enrolled(h, 'dora');
  const phone = await newDevice();
  const second = await rosterEntry({
    account: 'dora', seq: 2, prevHash: hexToBytes(first.hash), action: 'enroll', device: phone.device, signKey: phone.signKey,
    encKey: phone.encKey, signer: root.device, signerPriv: root.privateKey, subjectPriv: phone.privateKey,
    pairing: { nonceNew: Array(16).fill(1), nonceApprover: Array(16).fill(2) },
  });
  let res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: second.json } });
  assert.ok(res.status < 300, JSON.stringify(res.json));
  assert.equal((await answer(h, 'dora', phone, await ask(h, 'dora', phone.device))).status, 200);
  const mine = (await answer(h, 'dora', phone, await ask(h, 'dora', phone.device))).json.token;
  const register = (bearer, generation = 1) =>
    h.call('POST', '/v2/recovery/register', { token: bearer, body: { verifier: 'ab'.repeat(32), meta: { header: 'synthetic' }, generation } });
  assert.equal((await register(mine, 10_001)).json.error.code, 'generation_too_high');
  assert.equal((await register(mine)).status, 200);
  assert.equal((await h.call('GET', '/v2/files', { token: mine })).status, 200);
  // A backend token names no device, so it does not reach these once the account has a device list.
  assert.equal((await register(token)).json.error.code, 'device_token_needed');
  assert.equal((await h.call('GET', '/v2/files', { token })).json.error.code, 'device_token_needed');
  const asked = await ask(h, 'dora', phone.device);
  const revoke = await rosterEntry({
    account: 'dora', seq: 3, prevHash: hexToBytes(second.hash), action: 'revoke', device: phone.device, signKey: phone.signKey,
    encKey: phone.encKey, signer: root.device, signerPriv: root.privateKey,
  });
  res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: revoke.json } });
  assert.ok(res.status < 300, JSON.stringify(res.json));
  assertRefused(await answer(h, 'dora', phone, asked));
  // The token it already had is over too, on every route.
  for (const path of ['/v2/files', '/v2/sync/roster?after=0', '/v1/sync/zones/vault/changes?since=0']) {
    assert.equal((await h.call('GET', path, { token: mine })).json.error.code, 'device_revoked', path);
  }
  assert.equal((await register(mine, 2)).json.error.code, 'device_revoked');
  assert.equal((await h.call('DELETE', '/v1/sync/account', { token: mine, headers: { 'x-rightkit-confirm': 'erase-account' } })).status, 401);
});

test('once an account has devices, only one of them or an erase token deletes it', async (t) => {
  const h = await startHarness(t);
  const { token } = await enrolled(h, 'dora');
  const erase = (bearer) => h.call('DELETE', '/v1/sync/account', { token: bearer, headers: { 'x-rightkit-confirm': 'erase-account' } });
  // A token of the account backend names no device: a revoked device may have kept it.
  assert.equal((await erase(token)).json.error.code, 'erase_token_needed');
  const minted = await h.token('dora', 'rightpass', { act: 'erase' });
  assert.equal((await h.call('GET', '/v2/sync/roster?after=0', { token: minted })).json.error.code, 'erase_only');
  assert.equal((await h.call('GET', '/v2/sync/roster?after=0', { token: await h.token('dora', 'rightpass', { act: 'other' }) })).status, 401);
  assert.equal((await erase(minted)).status, 200);
  // A retry with the same token still works.
  assert.equal((await erase(minted)).status, 200);
});

test('a device on the list may delete the account', async (t) => {
  const h = await startHarness(t);
  const { root } = await enrolled(h, 'dora');
  const signedIn = await answer(h, 'dora', root, await ask(h, 'dora', root.device));
  assert.equal((await h.call('DELETE', '/v1/sync/account', { token: signedIn.json.token, headers: { 'x-rightkit-confirm': 'erase-account' } })).status, 200);
});

test('somebody who knows only the account id cannot use up a device sign-in limit', async (t) => {
  const h = await startHarness(t);
  const { root } = await enrolled(h, 'dora');
  const stranger = (await newDevice()).device;
  for (let i = 0; i < 59; i++) await h.call('POST', '/v2/device/challenge', { body: { account: 'dora', device: stranger } });
  await h.store.env.DB_0.prepare("DELETE FROM v2_throttle WHERE scope LIKE 'ip_%'").run();
  await h.store.env.DB_1.prepare("DELETE FROM v2_throttle WHERE scope LIKE 'ip_%'").run();
  for (let i = 0; i < 2; i++) await h.call('POST', '/v2/device/challenge', { body: { account: 'dora', device: stranger } });
  assert.equal((await h.call('POST', '/v2/device/challenge', { body: { account: 'dora', device: stranger } })).status, 429);
  assert.equal((await answer(h, 'dora', root, await ask(h, 'dora', root.device))).status, 200);
});
