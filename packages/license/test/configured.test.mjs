import { test } from 'node:test';
import assert from 'node:assert/strict';
import { isLicenseConfigured, licensingEnabled } from '../dist/index.js';

test('licensing is configured unless the native side says it is disabled', () => {
  assert.equal(isLicenseConfigured(null), false);
  assert.equal(isLicenseConfigured({ mode: 'disabled' }), false);
  assert.equal(isLicenseConfigured({ mode: 'configured' }), true);
});

test('licensing is not asked about without a native host', async () => {
  let asked = 0;
  const client = { status: async () => { asked += 1; return { mode: 'configured' }; } };
  assert.equal(await licensingEnabled(client, () => false), false);
  assert.equal(asked, 0);
  assert.equal(await licensingEnabled(client, () => true), true);
  assert.equal(asked, 1);
});
