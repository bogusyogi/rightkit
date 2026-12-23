import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { hasFeature, isLicensed, isPro, satisfiesRequirement, tierAtLeast } from './index.js';
import type { LicenseView } from './index.js';

// Made-up native view: an active, configured, pro licence with one feature.
const activeView = (): LicenseView => ({
  mode: 'configured',
  status: 'active',
  lifecycle: 'active',
  tier: 'pro',
  features: [],
  kind: 'term',
  stage: 'final',
  validUntil: 1_800_000_000_000,
  confirmationDueAt: null,
  staleSince: null,
  licenseIdSuffix: 'ab12',
  busy: false,
  unresolved: false,
  revisionState: 'active',
  message: 'unknown',
});

describe('native display helpers', () => {
  it('consumes native lifecycle without extending expiry locally', () => {
    const view = activeView();
    view.validUntil = 0;
    assert.equal(isLicensed(view), true);
    view.lifecycle = 'expired';
    view.status = 'expired';
    assert.equal(isLicensed(view), false);
  });

  it('fails closed for busy, unresolved, tombstone & disabled views', () => {
    const view = activeView();
    const denied: LicenseView[] = [
      { ...view, busy: true },
      { ...view, unresolved: true },
      { ...view, revisionState: 'tombstone' },
      { ...view, mode: 'disabled' },
    ];
    for (const item of denied) {
      assert.equal(isLicensed(item), false);
      assert.equal(isPro(item), false);
      assert.equal(satisfiesRequirement(item, {}), false);
      assert.equal(hasFeature(item, 'export'), false);
    }
  });

  it('preserves tier & feature display requirements', () => {
    const view = activeView();
    view.features = ['export'];
    assert.equal(tierAtLeast(view, 'plus'), true);
    assert.equal(tierAtLeast(view, 'unknown'), false);
    assert.equal(satisfiesRequirement(view, { tier: 'pro', feature: 'export' }), true);
    assert.equal(satisfiesRequirement(view, { anyFeature: ['missing'] }), false);
  });
});
