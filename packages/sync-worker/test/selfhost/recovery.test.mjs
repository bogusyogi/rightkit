import test from 'node:test';
import assert from 'node:assert/strict';
import { bytes, concat, startHarness, toHex } from './harness.mjs';

const PROOF_DOMAIN = 'rightpass-recovery/1 proof\0';

/** The exact bytes the client signs: the domain label, then the proof text the challenge and account bind. */
async function signProof(privateKey, ch, account, lookup) {
  const message = ['rightpass-recovery/1', account, lookup, ch.challenge, ch.audience, String(ch.expiresAt)].join('\n');
  const sig = await crypto.subtle.sign({ name: 'Ed25519' }, privateKey, concat(bytes(PROOF_DOMAIN), bytes(message)));
  return toHex(new Uint8Array(sig));
}

async function newKey() {
  const pair = await crypto.subtle.generateKey({ name: 'Ed25519' }, true, ['sign', 'verify']);
  const publicHex = toHex(new Uint8Array(await crypto.subtle.exportKey('raw', pair.publicKey)));
  return { privateKey: pair.privateKey, publicHex };
}

test('recovery: a good proof opens a session; replayed, forged, expired and locked-out proofs are refused', async (t) => {
  const h = await startHarness(t);
  const owner = await h.token('alice');
  const key = await newKey();
  const reg = await h.call('POST', '/v2/recovery/register', {
    token: owner,
    body: { verifier: key.publicHex, meta: { header: 'synthetic' }, generation: 0 },
  });
  assert.equal(reg.status, 200, JSON.stringify(reg.json));
  const lookup = toHex(crypto.getRandomValues(new Uint8Array(32)));
  const challenge = async () => {
    const res = await h.call('POST', '/v2/recovery/challenge', { body: { account: 'alice', lookup } });
    assert.equal(res.status, 200, JSON.stringify(res.json));
    return res.json;
  };
  const session = (ch, signature) =>
    h.call('POST', '/v2/recovery/session', { body: { account: 'alice', lookup, challenge: ch.challenge, signature } });
  const refused = (res) => {
    assert.equal(res.status, 401, JSON.stringify(res.json));
    assert.equal(res.json.error.code, 'recovery_failed');
  };

  // 1. A good proof opens a session, and the session reads the bundle.
  const first = await challenge();
  const good = await session(first, await signProof(key.privateKey, first, 'alice', lookup));
  assert.equal(good.status, 200, JSON.stringify(good.json));
  assert.equal(good.json.scope, 'recovery');
  const bundle = await h.call('GET', '/v2/recovery/bundle', { token: good.json.token });
  assert.equal(bundle.status, 200);
  assert.equal(bundle.json.generation, 0);
  assert.deepEqual(bundle.json.meta, { header: 'synthetic' });

  // 2. The same proof again: its challenge was used up when it was first presented.
  refused(await session(first, await signProof(key.privateKey, first, 'alice', lookup)));

  // 3. An earlier proof on a new challenge: the proof names its challenge, so it does not verify.
  const second = await challenge();
  refused(await session(second, await signProof(key.privateKey, first, 'alice', lookup)));

  // 4. A proof by another key.
  const forger = await newKey();
  const third = await challenge();
  refused(await session(third, await signProof(forger.privateKey, third, 'alice', lookup)));

  // 5. An expired challenge (two minutes): the proof is right, the window has closed.
  const fourth = await challenge();
  h.clock.now += 3 * 60_000;
  refused(await session(fourth, await signProof(key.privateKey, fourth, 'alice', lookup)));

  // 6. The fifth failure starts a lockout: even the right key is refused, and a new challenge is too.
  const fifth = await challenge();
  refused(await session(fifth, await signProof(forger.privateKey, fifth, 'alice', lookup)));
  const locked = await h.call('POST', '/v2/recovery/challenge', { body: { account: 'alice', lookup } });
  assert.equal(locked.status, 429);
  assert.equal(locked.json.error.code, 'rate_limited');

  // 7. After the lockout the right key works again.
  h.clock.now += 61_000;
  const again = await challenge();
  const back = await session(again, await signProof(key.privateKey, again, 'alice', lookup));
  assert.equal(back.status, 200, JSON.stringify(back.json));
});
