// Protocol-level witness for other hosts of rightkit-sync-v2/1. No SQL, Cloudflare bindings, or production data.
// The adapter provides call(), token() for synthetic principals, and restart() over the same durable files.
import assert from 'node:assert/strict';
import { ZERO, ZERO_HEX, chainLink, hexToBytes, newDevice, putOp, rosterEntry } from './v2-fixtures.mjs';

export async function assertV2RestartContract(h) {
  const account = 'synthetic-vault';
  const token = await h.token(account);
  const dev = await newDevice();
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

  async function readJson(method, path, auth, body, status = 200) {
    const response = await h.call(method, path, { token: auth, body });
    assert.equal(response.status, status, `${method} ${path}`);
    return response.json;
  }

  const roster = '/v2/sync/roster';
  const push = '/v2/sync/log/push';
  const log = (cursor) => `/v2/sync/log?after=${cursor}&limit=1&device=${dev.device}`;
  const { outcome: enrolled } = await readJson('POST', roster, token, { entry: root.json });
  assert.equal(enrolled, 'appended');

  const first = await putOp({ account, device: dev.device, privateKey: dev.privateKey, counter: 1, item: 'first' });
  const firstLink = await chainLink(ZERO, 1, first.op_id);
  const firstBatch = { ops: [{ seq: 1, prev: ZERO_HEX, op: first }] };

  // Deliberately do not use the append receipt to establish the expected position/link.
  // This is a clean restart followed by a retry, not a simulated process crash.
  await readJson('POST', push, token, firstBatch);
  await h.restart();

  const { outcome: duplicateEnrollment } = await readJson('POST', roster, token, { entry: root.json });
  assert.equal(duplicateEnrollment, 'already_present');
  const retry = await readJson('POST', push, token, firstBatch);
  assert.deepEqual(retry.outcomes, [{ status: 'duplicate', server_seq: 1, link: firstLink }]);
  assert.equal(retry.head_seq, 1);
  assert.equal(retry.head_link, firstLink);

  const next = await putOp({ account, device: dev.device, privateKey: dev.privateKey, counter: 2, item: 'next' });
  const nextLink = await chainLink(hexToBytes(firstLink), 2, next.op_id);
  const appended = await readJson('POST', push, token, { ops: [{ seq: 2, prev: firstLink, op: next }] });
  assert.deepEqual(appended.outcomes, [{ status: 'accepted', server_seq: 2, link: nextLink }]);
  await h.restart();

  const page1 = await readJson('GET', log(0), token);
  assert.deepEqual(page1.ops, [{ server_seq: 1, op: first }]);
  assert.equal(page1.head_seq, 2);
  assert.equal(page1.head_link, nextLink);
  assert.equal(page1.prev_link, ZERO_HEX);
  assert.equal(page1.more, true);

  const page2 = await readJson('GET', log(1), token);
  assert.deepEqual(page2.ops, [{ server_seq: 2, op: next }]);
  assert.equal(page2.head_seq, 2);
  assert.equal(page2.head_link, nextLink);
  assert.equal(page2.prev_link, firstLink);
  assert.equal(page2.more, false);

  const empty = await readJson('GET', log(2), token);
  assert.deepEqual(empty.ops, []);
  assert.equal(empty.prev_link, nextLink);
  assert.equal(empty.more, false);
  const ahead = await readJson('GET', log(3), token, undefined, 409);
  assert.equal(ahead.error.code, 'cursor_ahead');

  for (const other of [await h.token('another-synthetic-vault'), await h.token(account, 'heardright')]) {
    const isolated = await readJson('GET', log(0), other);
    assert.deepEqual(isolated.ops, []);
    assert.equal(isolated.head_seq, 0);
    assert.equal(isolated.head_link, ZERO_HEX);
  }
}
