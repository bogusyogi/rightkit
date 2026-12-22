import test from 'node:test';
import assert from 'node:assert/strict';
import { recordOf, startHarness, text } from './harness.mjs';

const ERASE = { 'x-rightkit-confirm': 'erase-account' };

async function prepareAndSave(h, token, zone, records, policy = 'overwrite') {
  const prep = await h.call('POST', `/v1/sync/zones/${zone}`, { token });
  assert.equal(prep.status, 200);
  const save = await h.call('POST', `/v1/sync/zones/${zone}/save`, { token, body: { policy, records } });
  assert.equal(save.status, 200, JSON.stringify(save.json));
  return save.json.outcomes;
}

test('one account cannot read, list, write or erase another account records', async (t) => {
  const h = await startHarness(t);
  const alice = await h.token('alice');
  const bob = await h.token('bob');
  const aliceOutcomes = await prepareAndSave(h, alice, 'vault', [
    recordOf('a-small', 'alice small'),
    recordOf('a-big', 'x'.repeat(200)),
  ]);
  assert.deepEqual(
    aliceOutcomes.map((o) => o.status),
    ['ok', 'ok'],
  );
  await prepareAndSave(h, bob, 'vault', []);

  // Bob cannot read Alice's record by name, and his listing holds none of her rows.
  const peek = await h.call('GET', '/v1/sync/zones/vault/records/a-small', { token: bob });
  assert.equal(peek.status, 200);
  assert.equal(peek.json.record, null);
  const bobEmpty = await h.call('GET', '/v1/sync/zones/vault/changes?since=0', { token: bob });
  assert.deepEqual(bobEmpty.json.records, []);

  // Bob writes under Alice's name: he gets a row of his own and Alice's record is unchanged.
  const bobSave = await prepareAndSave(h, bob, 'vault', [recordOf('a-small', 'bob value')], 'if_server_unchanged');
  assert.deepEqual(
    bobSave.map((o) => o.status),
    ['ok'],
  );
  const aliceRead = await h.call('GET', '/v1/sync/zones/vault/records/a-small', { token: alice });
  assert.equal(text(aliceRead.json.record.enc), 'alice small');
  const bobList = await h.call('GET', '/v1/sync/zones/vault/changes?since=0', { token: bob });
  assert.deepEqual(
    bobList.json.records.map((r) => r.name),
    ['a-small'],
  );
  assert.equal(text(bobList.json.records[0].enc), 'bob value');

  // Alice's listing is hers alone, in write order.
  const aliceList = await h.call('GET', '/v1/sync/zones/vault/changes?since=0', { token: alice });
  assert.deepEqual(
    aliceList.json.records.map((r) => r.name),
    ['a-small', 'a-big'],
  );

  // Bob erases: only his rows go. Alice keeps hers, including the body held in R2.
  const erased = await h.call('DELETE', '/v1/sync/account', { token: bob, headers: ERASE });
  assert.equal(erased.status, 200);
  assert.equal(erased.json.erased.records, 1);
  assert.equal(erased.json.erased.blobs, 0);
  assert.equal(await h.countRows('records', 'bob'), 0);
  assert.equal(await h.countRows('zones', 'bob'), 0);
  assert.equal(await h.countRows('records', 'alice'), 2);
  const aliceAfter = await h.call('GET', '/v1/sync/zones/vault/changes?since=0', { token: alice });
  assert.deepEqual(
    aliceAfter.json.records.map((r) => r.name),
    ['a-small', 'a-big'],
  );
  const big = await h.call('GET', '/v1/sync/zones/vault/records/a-big', { token: alice });
  assert.equal(text(big.json.record.enc), 'x'.repeat(200));
});

test('erase removes the account rows and its R2 bodies, and no other account rows or bodies', async (t) => {
  const h = await startHarness(t);
  const alice = await h.token('alice');
  const bob = await h.token('bob');
  await prepareAndSave(h, alice, 'vault', [recordOf('a-big', 'a'.repeat(300))]);
  await prepareAndSave(h, bob, 'vault', [recordOf('b-big', 'b'.repeat(300))]);
  assert.equal((await h.store.env.BLOBS.list({ prefix: 'rightpass/alice/' })).objects.length, 1);
  assert.equal((await h.store.env.BLOBS.list({ prefix: 'rightpass/bob/' })).objects.length, 1);

  const erased = await h.call('DELETE', '/v1/sync/account', { token: alice, headers: ERASE });
  assert.equal(erased.status, 200);
  assert.equal(erased.json.erased.records, 1);
  assert.equal(erased.json.erased.blobs, 1);
  assert.equal(await h.countRows('records', 'alice'), 0);
  assert.equal((await h.store.env.BLOBS.list({ prefix: 'rightpass/alice/' })).objects.length, 0);
  assert.equal(await h.countRows('records', 'bob'), 1);
  assert.equal((await h.store.env.BLOBS.list({ prefix: 'rightpass/bob/' })).objects.length, 1);

  // Alice's old token is revoked by the erase; a retry of the erase is a no-op.
  const revoked = await h.call('GET', '/v1/sync/zones/vault/changes?since=0', { token: alice });
  assert.equal(revoked.status, 401);
  assert.equal(revoked.json.error.code, 'token_revoked');
  const retry = await h.call('DELETE', '/v1/sync/account', { token: alice, headers: ERASE });
  assert.equal(retry.status, 200);
  assert.equal(retry.json.erased.records, 0);

  const bobRead = await h.call('GET', '/v1/sync/zones/vault/records/b-big', { token: bob });
  assert.equal(text(bobRead.json.record.enc), 'b'.repeat(300));
});

test('an account in one app is invisible to the same account id in another app', async (t) => {
  const h = await startHarness(t);
  const rightpass = await h.token('carol', 'rightpass');
  const heardright = await h.token('carol', 'heardright');
  await prepareAndSave(h, rightpass, 'vault', [recordOf('only-rp', 'rightpass data')]);
  await prepareAndSave(h, heardright, 'vault', []);

  const peek = await h.call('GET', '/v1/sync/zones/vault/records/only-rp', { token: heardright });
  assert.equal(peek.json.record, null);
  const hrList = await h.call('GET', '/v1/sync/zones/vault/changes?since=0', { token: heardright });
  assert.deepEqual(hrList.json.records, []);

  // Erasing the heardright account leaves the rightpass account of the same id untouched.
  const erased = await h.call('DELETE', '/v1/sync/account', { token: heardright, headers: ERASE });
  assert.equal(erased.status, 200);
  assert.equal(erased.json.erased.records, 0);
  const rpList = await h.call('GET', '/v1/sync/zones/vault/changes?since=0', { token: rightpass });
  assert.deepEqual(
    rpList.json.records.map((r) => r.name),
    ['only-rp'],
  );

  // A sync token for an app this worker does not serve is refused.
  const foreign = await h.token('carol', 'otherapp');
  const refused = await h.call('GET', '/v1/sync/zones/vault/changes?since=0', { token: foreign });
  assert.equal(refused.status, 403);
  assert.equal(refused.json.error.code, 'app_not_allowed');

  // Recovery registration is for the RightPass app only.
  const register = await h.call('POST', '/v2/recovery/register', {
    token: await h.token('dora', 'heardright'),
    body: { verifier: '0'.repeat(64), meta: { header: 'synthetic' }, generation: 0 },
  });
  assert.equal(register.status, 403);
  assert.equal(register.json.error.code, 'app_not_allowed');
});

test('a token signed with another key is refused before any account data is read', async (t) => {
  const h = await startHarness(t);
  const forged = await h.token('alice', 'rightpass', { secret: 'a-different-test-secret-0123456789abcdef' });
  const res = await h.call('GET', '/v1/sync/zones/vault/changes?since=0', { token: forged });
  assert.equal(res.status, 401);
  assert.equal(res.json.error.code, 'invalid_token');
});
