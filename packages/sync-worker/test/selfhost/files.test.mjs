// Sealed attachments (/v2/files). Synthetic bytes only.
import test from 'node:test';
import assert from 'node:assert/strict';
import { startHarness, toHex } from './harness.mjs';
import { sha256 } from './v2-fixtures.mjs';

const ID = '00112233445566778899aabbccddeeff';
const sealed = (n, fill = 7) => new Uint8Array(n).fill(fill);

async function send(h, token, id, bytes, digest) {
  const headers = { authorization: `Bearer ${token}`, 'x-rightkit-sha256': digest ?? toHex(await sha256(bytes)) };
  const res = await fetch(`${h.base}/v2/files/${id}`, { method: 'POST', headers, body: bytes });
  return { status: res.status, json: await res.json() };
}

const fetchFile = (h, token, id) => fetch(`${h.base}/v2/files/${id}`, { headers: { authorization: `Bearer ${token}` } });

test('a file is stored once, listed, fetched whole by its account only, and deleted', async (t) => {
  const h = await startHarness(t);
  const token = await h.token('dora');
  const other = await h.token('evan');
  // Larger than any other request body may be.
  const bytes = sealed(9 * 1_048_576);
  assert.deepEqual(await send(h, token, ID, bytes), { status: 200, json: { stored: true } });
  assert.equal((await send(h, token, ID, bytes)).status, 200);
  const changed = await send(h, token, ID, sealed(20, 8));
  assert.equal(changed.status, 409);
  assert.equal(changed.json.error.code, 'file_exists');

  const list = await h.call('GET', '/v2/files', { token });
  assert.deepEqual(list.json.files.map(({ id, size }) => ({ id, size })), [{ id: ID, size: bytes.length }]);
  assert.ok(list.json.files[0].uploaded > 0);
  const got = await fetchFile(h, token, ID);
  assert.equal(got.status, 200);
  assert.deepEqual(new Uint8Array(await got.arrayBuffer()), bytes);

  assert.deepEqual((await h.call('GET', '/v2/files', { token: other })).json, { files: [] });
  assert.equal((await fetchFile(h, other, ID)).status, 404);
  assert.equal((await h.call('POST', '/v2/files/delete', { token: other, body: { ids: [ID] } })).status, 200);
  assert.equal((await fetchFile(h, token, ID)).status, 200);
  assert.equal((await h.call('GET', '/v2/files')).status, 401);

  assert.equal((await h.call('POST', '/v2/files/delete', { token, body: { ids: [ID] } })).status, 200);
  assert.equal((await fetchFile(h, token, ID)).status, 404);
});

test('bytes that do not match, bad names and a full account are refused and store nothing', async (t) => {
  const h = await startHarness(t, { source: { FILE_STORAGE_CAP_BYTES: '100' } });
  const token = await h.token('dora');
  assert.equal((await send(h, token, ID, sealed(10), '0'.repeat(64))).json.error.code, 'bad_file');
  assert.equal((await send(h, token, ID, sealed(10), 'nonsense')).status, 400);
  assert.equal((await send(h, token, 'not-an-id', sealed(10))).status, 404);
  assert.equal((await h.call('POST', '/v2/files/delete', { token, body: { ids: ['../x'] } })).status, 400);
  assert.equal((await send(h, token, ID, sealed(101))).json.error.code, 'quota_exceeded');
  assert.deepEqual((await h.call('GET', '/v2/files', { token })).json, { files: [] });
  assert.equal((await send(h, token, ID, sealed(100))).status, 200);
});

test('erasing the account removes its files', async (t) => {
  const h = await startHarness(t);
  const token = await h.token('dora');
  assert.equal((await send(h, token, ID, sealed(10))).status, 200);
  const erased = await h.call('DELETE', '/v1/sync/account', { token, headers: { 'x-rightkit-confirm': 'erase-account' } });
  assert.equal(erased.status, 200);
  assert.equal(erased.json.erased.blobs, 1);
});
