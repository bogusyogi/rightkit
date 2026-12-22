import test from 'node:test';
import assert from 'node:assert/strict';
import { startHarness } from './harness.mjs';
import { ZERO, ZERO_HEX, chainLink, hexToBytes, newDevice, putOp, rosterEntry } from './v2-fixtures.mjs';

const NONCES = {
  nonceNew: Array.from({ length: 16 }, (_, i) => i + 1),
  nonceApprover: Array.from({ length: 16 }, (_, i) => 100 + i),
};

/** Enrols `dev` as the root device of `account`. Returns the entry and its chain hash. */
async function enrollRoot(h, token, account, dev) {
  const root = await rosterEntry({
    account,
    seq: 1,
    action: 'enroll',
    device: dev.device,
    signKey: dev.signKey,
    encKey: dev.encKey,
    signer: dev.device,
    signerPriv: dev.privateKey,
  });
  const res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: root.json } });
  assert.equal(res.status, 200, JSON.stringify(res.json));
  assert.equal(res.json.outcome, 'appended');
  return root;
}

test('a repeated op id is stored once and answered with its original position', async (t) => {
  const h = await startHarness(t);
  const token = await h.token('alice');
  const dev = await newDevice();
  await enrollRoot(h, token, 'alice', dev);

  const op1 = await putOp({ account: 'alice', device: dev.device, privateKey: dev.privateKey, counter: 1, item: 'a' });
  const first = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: op1 }] } });
  assert.equal(first.status, 200);
  assert.equal(first.json.outcomes[0].status, 'accepted');
  assert.equal(first.json.outcomes[0].server_seq, 1);
  const link1 = first.json.outcomes[0].link;
  assert.equal(link1, await chainLink(ZERO, 1, op1.op_id));

  // The same op at another position and with another prev: a duplicate, with the original position and link.
  const again = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 5, prev: '1'.repeat(64), op: op1 }] } });
  assert.equal(again.status, 200);
  assert.equal(again.json.outcomes[0].status, 'duplicate');
  assert.equal(again.json.outcomes[0].server_seq, 1);
  assert.equal(again.json.outcomes[0].link, link1);

  // The same op twice in one push: the first lands, the second is refused.
  const op2 = await putOp({ account: 'alice', device: dev.device, privateKey: dev.privateKey, counter: 2, item: 'b' });
  const link2 = await chainLink(hexToBytes(link1), 2, op2.op_id);
  const twice = await h.call('POST', '/v2/sync/log/push', {
    token,
    body: {
      ops: [
        { seq: 2, prev: link1, op: op2 },
        { seq: 3, prev: link2, op: op2 },
      ],
    },
  });
  assert.equal(twice.json.outcomes[0].status, 'accepted');
  assert.equal(twice.json.outcomes[1].status, 'rejected');
  assert.equal(twice.json.outcomes[1].code, 'invalid_op');
  assert.equal(twice.json.head_seq, 2);

  const log = await h.call('GET', '/v2/sync/log?after=0&limit=200', { token });
  assert.deepEqual(
    log.json.ops.map((o) => o.server_seq),
    [1, 2],
  );
  assert.equal(await h.countRows('v2_log', 'alice'), 2);
});

test('a push that does not chain from the head is refused with the head to retry from', async (t) => {
  const h = await startHarness(t);
  const token = await h.token('alice');
  const dev = await newDevice();
  await enrollRoot(h, token, 'alice', dev);
  const op = await putOp({ account: 'alice', device: dev.device, privateKey: dev.privateKey, counter: 1, item: 'a' });
  const skipped = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 2, prev: ZERO_HEX, op }] } });
  assert.equal(skipped.json.outcomes[0].status, 'rejected');
  assert.equal(skipped.json.outcomes[0].code, 'chain_mismatch');
  assert.equal(skipped.json.outcomes[0].permanent, false);
  assert.equal(skipped.json.head_seq, 0);
  assert.equal(await h.countRows('v2_log', 'alice'), 0);
});

test('concurrent writers are ordered by the log, with no gap and no lost op', async (t) => {
  const h = await startHarness(t);
  const token = await h.token('alice');
  const dev = await newDevice();
  await enrollRoot(h, token, 'alice', dev);

  const writers = [0, 1, 2, 3, 4].map(async (i) => {
    const op = await putOp({ account: 'alice', device: dev.device, privateKey: dev.privateKey, counter: i + 1, item: `w${i}` });
    let head = { head_seq: 0, head_link: ZERO_HEX };
    for (let attempt = 0; attempt < 50; attempt++) {
      const res = await h.call('POST', '/v2/sync/log/push', {
        token,
        body: { ops: [{ seq: head.head_seq + 1, prev: head.head_link, op }] },
      });
      assert.equal(res.status, 200);
      const outcome = res.json.outcomes[0];
      if (outcome.status === 'accepted' || outcome.status === 'duplicate') return outcome.server_seq;
      assert.equal(outcome.code, 'chain_mismatch', JSON.stringify(outcome));
      head = res.json;
    }
    assert.fail(`writer ${i} never landed`);
  });
  const seqs = await Promise.all(writers);
  assert.equal(new Set(seqs).size, 5);

  const log = await h.call('GET', '/v2/sync/log?after=0&limit=200', { token });
  assert.deepEqual(
    log.json.ops.map((o) => o.server_seq),
    [1, 2, 3, 4, 5],
  );
  assert.equal(log.json.head_seq, 5);
  assert.equal(new Set(log.json.ops.map((o) => o.op.op_id)).size, 5);
  // The head link is the chain over the stored ops in order: nothing was reordered, forked or dropped.
  let link = ZERO_HEX;
  for (const row of log.json.ops) link = await chainLink(link, row.server_seq, row.op.op_id);
  assert.equal(log.json.head_link, link);
  assert.equal(await h.countRows('v2_log', 'alice'), 5);
});

test('roster changes are atomic: a refused entry changes nothing, an accepted one lands with its device', async (t) => {
  const h = await startHarness(t);
  const token = await h.token('alice');
  const d1 = await newDevice();
  const d2 = await newDevice();
  const root = await enrollRoot(h, token, 'alice', d1);
  const rootHash = hexToBytes(root.hash);

  // Revoking the last active device is refused.
  const lastDevice = await rosterEntry({
    account: 'alice',
    seq: 2,
    prevHash: rootHash,
    action: 'revoke',
    device: d1.device,
    signKey: d1.signKey,
    encKey: d1.encKey,
    signer: d1.device,
    signerPriv: d1.privateKey,
  });
  let res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: lastDevice.json } });
  assert.equal(res.status, 422);
  assert.equal(res.json.error.code, 'last_device');

  // An enrolment whose countersignature is not the new device's is refused.
  const forged = await rosterEntry({
    account: 'alice',
    seq: 2,
    prevHash: rootHash,
    action: 'enroll',
    device: d2.device,
    signKey: d2.signKey,
    encKey: d2.encKey,
    signer: d1.device,
    signerPriv: d1.privateKey,
    pairing: NONCES,
    subjectPriv: d1.privateKey,
  });
  res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: forged.json } });
  assert.equal(res.status, 422);
  assert.equal(res.json.error.code, 'bad_subject_signature');

  const before = await h.call('GET', '/v2/sync/roster', { token });
  assert.equal(before.json.head_seq, 1);
  assert.equal(before.json.entries.length, 1);
  assert.equal(await h.countRows('v2_roster', 'alice'), 1);
  assert.equal(await h.countRows('v2_devices', 'alice'), 1);

  // Until it is enrolled, the new device's ops are refused, and retryable.
  const early = await putOp({ account: 'alice', device: d2.device, privateKey: d2.privateKey, counter: 1, item: 'x' });
  res = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: early }] } });
  assert.equal(res.json.outcomes[0].code, 'device_unknown');
  assert.equal(res.json.outcomes[0].permanent, false);

  // A correct enrolment lands the roster entry and the device row together.
  const enrol = await rosterEntry({
    account: 'alice',
    seq: 2,
    prevHash: rootHash,
    action: 'enroll',
    device: d2.device,
    signKey: d2.signKey,
    encKey: d2.encKey,
    signer: d1.device,
    signerPriv: d1.privateKey,
    pairing: NONCES,
    subjectPriv: d2.privateKey,
  });
  res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: enrol.json } });
  assert.equal(res.status, 200);
  assert.equal(res.json.outcome, 'appended');
  assert.equal(res.json.head_seq, 2);
  assert.equal(await h.countRows('v2_roster', 'alice'), 2);
  assert.equal(await h.countRows('v2_devices', 'alice'), 2);

  // The same entry again is already present; a different entry at the same seq is refused.
  res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: enrol.json } });
  assert.equal(res.json.outcome, 'already_present');
  const other = await rosterEntry({
    account: 'alice',
    seq: 2,
    prevHash: rootHash,
    action: 'revoke',
    device: d2.device,
    signKey: d2.signKey,
    encKey: d2.encKey,
    signer: d1.device,
    signerPriv: d1.privateKey,
  });
  res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: other.json } });
  assert.equal(res.status, 409);
  assert.equal(res.json.error.code, 'seq_taken');
  assert.equal(await h.countRows('v2_roster', 'alice'), 2);

  // The enrolled device's op lands.
  const landed = await putOp({ account: 'alice', device: d2.device, privateKey: d2.privateKey, counter: 1, item: 'x' });
  res = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: landed }] } });
  assert.equal(res.json.outcomes[0].status, 'accepted');
  const link1 = res.json.outcomes[0].link;

  // A revocation lands; the revoked device's next op is refused for good.
  const revoke = await rosterEntry({
    account: 'alice',
    seq: 3,
    prevHash: hexToBytes(enrol.hash),
    action: 'revoke',
    device: d2.device,
    signKey: d2.signKey,
    encKey: d2.encKey,
    signer: d1.device,
    signerPriv: d1.privateKey,
  });
  res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: revoke.json } });
  assert.equal(res.status, 200);
  const late = await putOp({ account: 'alice', device: d2.device, privateKey: d2.privateKey, counter: 2, item: 'y' });
  res = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 2, prev: link1, op: late }] } });
  assert.equal(res.json.outcomes[0].status, 'rejected');
  assert.equal(res.json.outcomes[0].code, 'device_revoked');
  assert.equal(res.json.outcomes[0].permanent, true);
});

test('a bad signature is refused for a roster entry and for an op, and nothing is stored', async (t) => {
  const h = await startHarness(t);
  const token = await h.token('alice');
  const dev = await newDevice();
  const root = await rosterEntry({
    account: 'alice',
    seq: 1,
    action: 'enroll',
    device: dev.device,
    signKey: dev.signKey,
    encKey: dev.encKey,
    signer: dev.device,
    signerPriv: dev.privateKey,
  });
  const sig = root.json.signature;
  const flipped = { ...root.json, signature: (sig[0] === '0' ? '1' : '0') + sig.slice(1) };
  let res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: flipped } });
  assert.equal(res.status, 422);
  assert.equal(res.json.error.code, 'bad_signature');
  assert.equal(await h.countRows('v2_roster', 'alice'), 0);

  res = await h.call('POST', '/v2/sync/roster', { token, body: { entry: root.json } });
  assert.equal(res.json.outcome, 'appended');

  const forged = await putOp({
    account: 'alice',
    device: dev.device,
    privateKey: dev.privateKey,
    counter: 1,
    item: 'a',
    badSignature: true,
  });
  res = await h.call('POST', '/v2/sync/log/push', { token, body: { ops: [{ seq: 1, prev: ZERO_HEX, op: forged }] } });
  assert.equal(res.json.outcomes[0].status, 'rejected');
  assert.equal(res.json.outcomes[0].code, 'bad_signature');
  assert.equal(res.json.outcomes[0].permanent, true);
  assert.equal(res.json.head_seq, 0);
  assert.equal(await h.countRows('v2_log', 'alice'), 0);
});

test('an account cannot read or push the roster, ops or devices of another account', async (t) => {
  const h = await startHarness(t);
  const aliceToken = await h.token('alice');
  const bobToken = await h.token('bob');
  const dev = await newDevice();
  await enrollRoot(h, aliceToken, 'alice', dev);
  const op = await putOp({ account: 'alice', device: dev.device, privateKey: dev.privateKey, counter: 1, item: 'a' });
  const landed = await h.call('POST', '/v2/sync/log/push', { token: aliceToken, body: { ops: [{ seq: 1, prev: ZERO_HEX, op }] } });
  assert.equal(landed.json.outcomes[0].status, 'accepted');

  // Bob sees none of Alice's roster entries or operations, and his own log is empty.
  const roster = await h.call('GET', '/v2/sync/roster', { token: bobToken });
  assert.equal(roster.json.head_seq, 0);
  assert.deepEqual(roster.json.entries, []);
  const log = await h.call('GET', '/v2/sync/log?after=0&limit=200', { token: bobToken });
  assert.equal(log.json.head_seq, 0);
  assert.deepEqual(log.json.ops, []);

  // Bob cannot push Alice's op, even with Alice's own device key and a valid signature.
  const res = await h.call('POST', '/v2/sync/log/push', { token: bobToken, body: { ops: [{ seq: 1, prev: ZERO_HEX, op }] } });
  assert.equal(res.json.outcomes[0].status, 'rejected');
  assert.equal(res.json.outcomes[0].code, 'account_mismatch');
  assert.equal(await h.countRows('v2_log', 'alice'), 1);
  assert.equal(await h.countRows('v2_log', 'bob'), 0);
  assert.equal(await h.countRows('v2_devices', 'bob'), 0);
});
