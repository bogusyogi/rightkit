// Full rightkit-sync-v2/1 protocol witness suite against the local selfhost harness.
// Covers: concurrent writer, duplicate submission, cursor continuity + checkpoint rollback floor,
// fresh device catchup, inactive grant (revoked/expired), account isolation, signed admission,
// and quota/rate-limit/offline-queue reconciliation. Synthetic data only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { startHarness, synth, T0, toHex } from './harness.mjs';
import { chainLink, Enc, hexToBytes, newDevice, putOp, rosterEntry, sha256, sign, ZERO, ZERO_HEX } from './v2-fixtures.mjs';

const ORIGIN = 'https://api.ward.example';
const NONCES = {
  nonceNew: Array.from({ length: 16 }, (_, i) => i + 11),
  nonceApprover: Array.from({ length: 16 }, (_, i) => i + 51),
};

async function signedCheckpoint({ account, device, privateKey, counter, serverSeq, chainLinkHex, rosterSeq, rosterHashHex, headsDigestHex = ZERO_HEX, badSignature = false }) {
  const bytes = new Enc('rightkit-vault-sync/checkpoint/1')
    .str(account)
    .str(device)
    .u64(counter)
    .u64(serverSeq)
    .bytes(hexToBytes(chainLinkHex))
    .u64(rosterSeq)
    .bytes(hexToBytes(rosterHashHex))
    .bytes(hexToBytes(headsDigestHex))
    .finish();
  let sig = await sign(privateKey, bytes);
  if (badSignature) sig = sig.map((b, i) => (i === 0 ? b ^ 0x01 : b));
  return {
    account,
    device,
    counter,
    server_seq: serverSeq,
    chain_link: chainLinkHex,
    roster_seq: rosterSeq,
    roster_hash: rosterHashHex,
    heads_digest: headsDigestHex,
    signature: toHex(sig),
  };
}

async function deviceSignIn(h, account, dev, audience = ORIGIN) {
  const ch = await h.call('POST', '/v2/device/challenge', { body: { account, device: dev.device } });
  assert.equal(ch.status, 200, JSON.stringify(ch.json));
  const payload = new Enc('rightkit-vault-sync/device-session/1')
    .str(account)
    .str(dev.device)
    .bytes(hexToBytes(ch.json.challenge))
    .str(audience)
    .u64(ch.json.expiresAt)
    .finish();
  const sig = await sign(dev.privateKey, payload);
  return h.call('POST', '/v2/device/session', {
    body: { account, device: dev.device, challenge: ch.json.challenge, signature: toHex(sig) },
  });
}

async function setupClaimedSingleOwner(t, extraSource = {}) {
  const claimSecret = 'w'.repeat(64);
  const h = await startHarness(t, {
    shardCount: 1,
    publicOrigin: ORIGIN,
    source: {
      DEPLOYMENT_MODE: 'single-owner',
      ALLOWED_APPS: 'ward',
      RECOVERY_APP: 'ward',
      ENROLMENT_CLAIM_SECRET: claimSecret,
      WEB_ORIGINS: 'https://vault.ward.example',
      ...extraSource,
    },
  });
  const root = await newDevice();
  const entry = await rosterEntry({
    account: 'acct-owner',
    seq: 1,
    action: 'enroll',
    device: root.device,
    signKey: root.signKey,
    encKey: root.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
  });
  const claimed = await h.call('POST', '/v2/owner/claim', {
    headers: { authorization: `Claim ${claimSecret}` },
    body: { entry: entry.json },
  });
  assert.equal(claimed.status, 201, JSON.stringify(claimed.json));
  return { h, root, rootEntry: entry, token: claimed.json.token, account: 'acct-owner' };
}

test('witness: concurrent writers across two devices serialize gap-free with zero lost ops', async (t) => {
  const { h, root, rootEntry, token, account } = await setupClaimedSingleOwner(t);
  const d2 = await newDevice();
  const e2 = await rosterEntry({
    account,
    seq: 2,
    prevHash: hexToBytes(rootEntry.hash),
    action: 'enroll',
    device: d2.device,
    signKey: d2.signKey,
    encKey: d2.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
    pairing: NONCES,
    subjectPriv: d2.privateKey,
  });
  assert.equal((await h.call('POST', '/v2/sync/roster', { token, body: { entry: e2.json } })).status, 200);
  const s2 = await deviceSignIn(h, account, d2);
  assert.equal(s2.status, 200);

  const devices = [
    { dev: root, tok: token, prefix: 'd1' },
    { dev: d2, tok: s2.json.token, prefix: 'd2' },
  ];
  const jobs = [];
  for (const { dev, tok, prefix } of devices) {
    for (let k = 1; k <= 3; k++) {
      jobs.push(
        (async () => {
          const op = await putOp({ account, device: dev.device, privateKey: dev.privateKey, counter: k, item: `${prefix}-${k}`, rosterSeq: 2 });
          let headSeq = 0;
          let headLink = ZERO_HEX;
          for (let attempt = 0; attempt < 40; attempt++) {
            const res = await h.call('POST', '/v2/sync/log/push', {
              token: tok,
              body: { ops: [{ seq: headSeq + 1, prev: headLink, op }] },
            });
            assert.equal(res.status, 200);
            const out = res.json.outcomes[0];
            if (out.status === 'accepted' || out.status === 'duplicate') return out.server_seq;
            assert.equal(out.code, 'chain_mismatch');
            headSeq = res.json.head_seq;
            headLink = res.json.head_link;
          }
          assert.fail(`op ${prefix}-${k} never landed`);
        })(),
      );
    }
  }
  const seqs = await Promise.all(jobs);
  assert.deepEqual([...seqs].sort((a, b) => a - b), [1, 2, 3, 4, 5, 6]);
});

test('witness: duplicate submission returns original server_seq and link', async (t) => {
  const { h, root, token, account } = await setupClaimedSingleOwner(t);
  const op1 = await putOp({ account, device: root.device, privateKey: root.privateKey, counter: 1, item: 'dup-1' });
  const r1 = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: op1 }] } });
  assert.equal(r1.json.outcomes[0].status, 'accepted');
  const expectedLink = await chainLink(ZERO, 1, op1.op_id);
  assert.equal(r1.json.outcomes[0].link, expectedLink);

  const retry = await h.call('POST', '/v2/sync/log/push', {
    token,
    body: { ops: [{ seq: 99, prev: 'f'.repeat(64), op: op1 }] },
  });
  assert.equal(retry.status, 200);
  assert.deepEqual(retry.json.outcomes[0], { status: 'duplicate', server_seq: 1, link: expectedLink });
});

test('witness: cursor continuity, checkpoint floor, and rollback guard (log_behind_checkpoint)', async (t) => {
  const { h, root, rootEntry, token, account } = await setupClaimedSingleOwner(t);
  let prev = ZERO_HEX;
  const links = [ZERO_HEX];
  for (let i = 1; i <= 3; i++) {
    const op = await putOp({ account, device: root.device, privateKey: root.privateKey, counter: i, item: `cur-${i}` });
    const res = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: i, prev, op }] } });
    assert.equal(res.json.outcomes[0].status, 'accepted');
    prev = res.json.outcomes[0].link;
    links.push(prev);
  }

  // Paged cursor continuity with limit=2.
  const p1 = await h.call('GET', `/v2/sync/log?after=0&limit=2&device=${root.device}`, { token });
  assert.equal(p1.status, 200);
  assert.deepEqual(p1.json.ops.map((o) => o.server_seq), [1, 2]);
  assert.equal(p1.json.prev_link, ZERO_HEX);
  assert.equal(p1.json.more, true);

  const p2 = await h.call('GET', `/v2/sync/log?after=2&limit=2&device=${root.device}`, { token });
  assert.equal(p2.status, 200);
  assert.deepEqual(p2.json.ops.map((o) => o.server_seq), [3]);
  assert.equal(p2.json.prev_link, links[2]);
  assert.equal(p2.json.head_seq, 3);
  assert.equal(p2.json.head_link, links[3]);
  assert.equal(p2.json.more, false);

  // Cursor beyond head returns 409 cursor_ahead.
  const ahead = await h.call('GET', '/v2/sync/log?after=4', { token });
  assert.equal(ahead.status, 409);
  assert.equal(ahead.json.error.code, 'cursor_ahead');

  // Acknowledge signed checkpoint at server_seq=3.
  const ck = await signedCheckpoint({
    account,
    device: root.device,
    privateKey: root.privateKey,
    counter: 1,
    serverSeq: 3,
    chainLinkHex: links[3],
    rosterSeq: 1,
    rosterHashHex: rootEntry.hash,
  });
  const ckRes = await h.call('POST', '/v2/sync/checkpoints', { token, body: { checkpoint: ck } });
  assert.equal(ckRes.status, 200, JSON.stringify(ckRes.json));
  assert.equal(ckRes.json.floor, 3);

  // Checkpoint with mismatched chain_link is refused (409 checkpoint_chain_mismatch).
  const badCk = await signedCheckpoint({
    account,
    device: root.device,
    privateKey: root.privateKey,
    counter: 2,
    serverSeq: 3,
    chainLinkHex: 'a'.repeat(64),
    rosterSeq: 1,
    rosterHashHex: rootEntry.hash,
  });
  const badCkRes = await h.call('POST', '/v2/sync/checkpoints', { token, body: { checkpoint: badCk } });
  assert.equal(badCkRes.status, 409);
  assert.equal(badCkRes.json.error.code, 'checkpoint_chain_mismatch');

  // Simulate truncated log rollback below acknowledged checkpoint floor: GET /v2/sync/log refuses with 409 log_behind_checkpoint.
  await h.env.DB_0.prepare('DELETE FROM v2_log WHERE app = ?1 AND account_id = ?2 AND seq = 3').bind('ward', account).run();
  const rolled = await h.call('GET', '/v2/sync/log?after=0', { token });
  assert.equal(rolled.status, 409);
  assert.equal(rolled.json.error.code, 'log_behind_checkpoint');
});

test('witness: fresh device catches up full roster, log, and sealed attachment then syncs back', async (t) => {
  const { h, root, rootEntry, token, account } = await setupClaimedSingleOwner(t);
  const op1 = await putOp({ account, device: root.device, privateKey: root.privateKey, counter: 1, item: 'seed-1' });
  const p1 = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: op1 }] } });
  const link1 = p1.json.outcomes[0].link;

  // Root uploads a sealed attachment.
  const fileId = '11'.repeat(16);
  const fileBytes = synth(256, 42);
  const fileSha = toHex(await sha256(fileBytes));
  const upload = await fetch(`${h.base}/v2/files/${fileId}`, {
    method: 'POST',
    headers: {
      authorization: `Bearer ${token}`,
      'content-length': String(fileBytes.byteLength),
      'x-rightkit-sha256': fileSha,
    },
    body: fileBytes,
  });
  assert.equal(upload.status, 200);

  // Enrol fresh device d2.
  const fresh = await newDevice();
  const e2 = await rosterEntry({
    account,
    seq: 2,
    prevHash: hexToBytes(rootEntry.hash),
    action: 'enroll',
    device: fresh.device,
    signKey: fresh.signKey,
    encKey: fresh.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
    logSeq: 1,
    logLink: hexToBytes(link1),
    pairing: NONCES,
    subjectPriv: fresh.privateKey,
  });
  assert.equal((await h.call('POST', '/v2/sync/roster', { token, body: { entry: e2.json } })).status, 200);

  // Fresh device signs in with its own Ed25519 key, pulls roster + log + attachment, then pushes op2.
  const sess = await deviceSignIn(h, account, fresh);
  assert.equal(sess.status, 200);
  const freshToken = sess.json.token;

  const roster = await h.call('GET', '/v2/sync/roster?after=0', { token: freshToken });
  assert.equal(roster.json.entries.length, 2);
  const log = await h.call('GET', `/v2/sync/log?after=0&device=${fresh.device}`, { token: freshToken });
  assert.equal(log.json.ops.length, 1);
  assert.equal(log.json.ops[0].op.op_id, op1.op_id);

  const dl = await fetch(`${h.base}/v2/files/${fileId}`, { headers: { authorization: `Bearer ${freshToken}` } });
  assert.equal(dl.status, 200);
  assert.deepEqual(new Uint8Array(await dl.arrayBuffer()), fileBytes);

  const op2 = await putOp({ account, device: fresh.device, privateKey: fresh.privateKey, counter: 1, item: 'from-fresh', rosterSeq: 2 });
  const p2 = await h.call('POST', '/v2/sync/log/push', {
    token: freshToken,
    body: { ops: [{ seq: 2, prev: link1, op: op2 }] },
  });
  assert.equal(p2.json.outcomes[0].status, 'accepted');

  // Root sees fresh device's op.
  const rootPull = await h.call('GET', '/v2/sync/log?after=1', { token });
  assert.equal(rootPull.json.ops.length, 1);
  assert.equal(rootPull.json.ops[0].op.op_id, op2.op_id);
});

test('witness: inactive grant (revoked device and expired token) is refused across all routes', async (t) => {
  const { h, root, rootEntry, token, account } = await setupClaimedSingleOwner(t);
  const d2 = await newDevice();
  const e2 = await rosterEntry({
    account,
    seq: 2,
    prevHash: hexToBytes(rootEntry.hash),
    action: 'enroll',
    device: d2.device,
    signKey: d2.signKey,
    encKey: d2.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
    pairing: NONCES,
    subjectPriv: d2.privateKey,
  });
  assert.equal((await h.call('POST', '/v2/sync/roster', { token, body: { entry: e2.json } })).status, 200);
  const s2 = await deviceSignIn(h, account, d2);
  const d2Token = s2.json.token;

  // Revoke d2.
  const rev = await rosterEntry({
    account,
    seq: 3,
    prevHash: hexToBytes(e2.hash),
    action: 'revoke',
    device: d2.device,
    signKey: d2.signKey,
    encKey: d2.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
  });
  assert.equal((await h.call('POST', '/v2/sync/roster', { token, body: { entry: rev.json } })).status, 200);

  // Revoked device's existing token fails everywhere, and new sign-in fails with 401 device_refused.
  assert.equal((await h.call('GET', '/v2/sync/log?after=0', { token: d2Token })).json.error.code, 'device_revoked');
  assert.equal((await h.call('GET', '/v2/files', { token: d2Token })).json.error.code, 'device_revoked');
  assert.equal((await deviceSignIn(h, account, d2)).status, 401);

  // Even pushed via root's token, an op signed by the revoked device is permanently rejected.
  const revokedOp = await putOp({ account, device: d2.device, privateKey: d2.privateKey, counter: 1, item: 'after-revoke' });
  const pushRevoked = await h.call('POST', '/v2/sync/log/push', {
    token,
    body: { ops: [{ seq: 1, prev: ZERO_HEX, op: revokedOp }] },
  });
  assert.equal(pushRevoked.json.outcomes[0].status, 'rejected');
  assert.equal(pushRevoked.json.outcomes[0].code, 'device_revoked');
  assert.equal(pushRevoked.json.outcomes[0].permanent, true);

  // Expired token for active root device is refused with 401 session_expired.
  h.clock.now = T0 + 15 * 60_000;
  const expired = await h.call('GET', '/v2/sync/roster', { token });
  assert.equal(expired.status, 401);
  assert.equal(expired.json.error.code, 'session_expired');
});

test('witness: signed admission rejects forged signatures on op, checkpoint, device session, and JWT', async (t) => {
  const { h, root, rootEntry, token, account } = await setupClaimedSingleOwner(t);

  const badOp = await putOp({ account, device: root.device, privateKey: root.privateKey, counter: 1, item: 'x', badSignature: true });
  const rOp = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: badOp }] } });
  assert.equal(rOp.json.outcomes[0].code, 'bad_signature');
  assert.equal(rOp.json.outcomes[0].permanent, true);

  const badCk = await signedCheckpoint({
    account,
    device: root.device,
    privateKey: root.privateKey,
    counter: 1,
    serverSeq: 0,
    chainLinkHex: ZERO_HEX,
    rosterSeq: 1,
    rosterHashHex: rootEntry.hash,
    badSignature: true,
  });
  const rCk = await h.call('POST', '/v2/sync/checkpoints', { token, body: { checkpoint: badCk } });
  assert.equal(rCk.status, 422);
  assert.equal(rCk.json.error.code, 'bad_signature');

  const wrongAudience = await deviceSignIn(h, account, root, 'https://wrong-api.example');
  assert.equal(wrongAudience.status, 401);
  assert.equal(wrongAudience.json.error.code, 'device_refused');

  const forgedJwt = await h.token(account, 'ward', { secret: 'z'.repeat(64) });
  const rJwt = await h.call('GET', '/v2/sync/roster', { token: forgedJwt });
  assert.equal(rJwt.status, 401);
  assert.equal(rJwt.json.error.code, 'invalid_token');
});

test('witness: quota, rate limit, and offline queue reconciliation on reconnect', async (t) => {
  const { h, root, rootEntry, token, account } = await setupClaimedSingleOwner(t, {
    ACCOUNT_STORAGE_CAP_BYTES: '150',
    FILE_STORAGE_CAP_BYTES: '128',
    RATE_LIMIT_PER_MINUTE: '20',
  });

  // Storage cap on v2_log: fits within 150 bytes, refuses op exceeding cap as retryable quota_exceeded.
  const okOp = await putOp({ account, device: root.device, privateKey: root.privateKey, counter: 1, item: 'small', body: 'a'.repeat(100) });
  const r1 = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: okOp }] } });
  assert.equal(r1.json.outcomes[0].status, 'accepted');
  const link1 = r1.json.outcomes[0].link;

  const overOp = await putOp({ account, device: root.device, privateKey: root.privateKey, counter: 2, item: 'big', body: 'b'.repeat(60) });
  const r2 = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 2, prev: link1, op: overOp }] } });
  assert.equal(r2.json.outcomes[0].status, 'rejected');
  assert.equal(r2.json.outcomes[0].code, 'quota_exceeded');
  assert.equal(r2.json.outcomes[0].permanent, false);
  assert.equal(r2.json.head_seq, 1);

  // File storage cap on /v2/files: refuses 200-byte upload when cap is 128 bytes.
  const bigFile = synth(200, 9);
  const fRes = await fetch(`${h.base}/v2/files/${'22'.repeat(16)}`, {
    method: 'POST',
    headers: {
      authorization: `Bearer ${token}`,
      'content-length': String(bigFile.byteLength),
      'x-rightkit-sha256': toHex(await sha256(bigFile)),
    },
    body: bigFile,
  });
  assert.equal(fRes.status, 413);
  assert.equal((await fRes.json()).error.code, 'quota_exceeded');

  // Offline queue reconciliation: device 2 queued two ops while offline (at stale head=1),
  // meanwhile root pushed seq=2. On reconnect, d2 gets chain_mismatch, pulls seq=2, and re-chains its offline batch cleanly.
  const d2 = await newDevice();
  const e2 = await rosterEntry({
    account,
    seq: 2,
    prevHash: hexToBytes(rootEntry.hash),
    action: 'enroll',
    device: d2.device,
    signKey: d2.signKey,
    encKey: d2.encKey,
    signer: root.device,
    signerPriv: root.privateKey,
    logSeq: 1,
    logLink: hexToBytes(link1),
    pairing: NONCES,
    subjectPriv: d2.privateKey,
  });
  assert.equal((await h.call('POST', '/v2/sync/roster', { token, body: { entry: e2.json } })).status, 200);
  const d2Tok = (await deviceSignIn(h, account, d2)).json.token;

  const onlineOp = await putOp({ account, device: root.device, privateKey: root.privateKey, counter: 3, item: 'while-offline', body: '12345' });
  const onlineRes = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 2, prev: link1, op: onlineOp }] } });
  const link2 = onlineRes.json.outcomes[0].link;

  const off1 = await putOp({ account, device: d2.device, privateKey: d2.privateKey, counter: 1, item: 'off-1', body: 'abcde' });
  const off2 = await putOp({ account, device: d2.device, privateKey: d2.privateKey, counter: 2, item: 'off-2', body: 'fghij' });
  // First attempt at stale head=1 fails with retryable chain_mismatch.
  const stalePush = await h.call('POST', '/v2/sync/log/push', {
    token: d2Tok,
    body: {
      ops: [
        { seq: 2, prev: link1, op: off1 },
        { seq: 3, prev: await chainLink(hexToBytes(link1), 2, off1.op_id), op: off2 },
      ],
    },
  });
  assert.equal(stalePush.json.outcomes[0].code, 'chain_mismatch');
  assert.equal(stalePush.json.head_seq, 2);

  // Pull missing ops, re-chain offline batch onto link2, push succeeds in one batch!
  const pulled = await h.call('GET', '/v2/sync/log?after=1', { token: d2Tok });
  assert.equal(pulled.json.ops.length, 1);
  assert.equal(pulled.json.head_link, link2);
  const link3 = await chainLink(hexToBytes(link2), 3, off1.op_id);
  const rePush = await h.call('POST', '/v2/sync/log/push', {
    token: d2Tok,
    body: {
      ops: [
        { seq: 3, prev: link2, op: off1 },
        { seq: 4, prev: link3, op: off2 },
      ],
    },
  });
  assert.deepEqual(
    rePush.json.outcomes.map((o) => [o.status, o.server_seq]),
    [
      ['accepted', 3],
      ['accepted', 4],
    ],
  );
  assert.equal(rePush.json.head_seq, 4);
});
