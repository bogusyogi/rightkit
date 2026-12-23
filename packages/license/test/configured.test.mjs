import { test } from 'node:test';
import assert from 'node:assert/strict';
import { isLicenseConfigured } from '../dist/index.js';

test('licensing is configured unless the native side says it is disabled', () => {
  assert.equal(isLicenseConfigured(null), false);
  assert.equal(isLicenseConfigured({ mode: 'disabled' }), false);
  assert.equal(isLicenseConfigured({ mode: 'configured' }), true);
});
