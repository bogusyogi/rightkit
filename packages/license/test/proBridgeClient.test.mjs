import assert from 'node:assert/strict';
import test from 'node:test';
import { createLicenseClient, createProBridgeClient, licenseClientWithProBridge } from '../dist/index.js';

const view = (status) => ({ status, tier: 'pro', expiresAt: null, graceUntil: null, lastVerifiedAt: null, message: null });

function setup(client) {
  const calls = [];
  const bridge = createProBridgeClient({ invoke: async (command, args) => { calls.push([command, args]); } });
  return { calls, wrapped: licenseClientWithProBridge(client, bridge) };
}

test('an active activation lifts the bridge suppression and answers the same view', async () => {
  const active = view('active');
  const { calls, wrapped } = setup({ activate: async () => active });
  assert.equal(await wrapped.activate('KEY'), active);
  assert.deepEqual(calls, [['pro_bridge_suppress_consumption', { suppressed: false }]]);
});

test('a refused or failed activation leaves the suppression in place', async () => {
  const refused = setup({ activate: async () => view('none') });
  await refused.wrapped.activate('KEY');
  assert.deepEqual(refused.calls, []);
  const failed = setup({ activate: async () => { throw new Error('offline'); } });
  await assert.rejects(failed.wrapped.activate('KEY'), /offline/);
  assert.deepEqual(failed.calls, []);
});

test('the other calls stay those of the licence client', () => {
  const client = createLicenseClient({ invoke: async () => ({}), listen: async () => () => {} });
  const { wrapped } = setup(client);
  for (const name of ['status', 'refresh', 'deactivate', 'onChange']) assert.equal(wrapped[name], client[name]);
});
