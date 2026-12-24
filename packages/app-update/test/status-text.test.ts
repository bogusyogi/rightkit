import { describe, expect, it } from 'vitest';
import type { AutoUpdateStatus } from '../src/index.js';
import { updateStatusText, type UpdateStatusTextLabels } from '../src/status-text.js';

const labels: UpdateStatusTextLabels = {
  upToDate: 'up to date',
  patchAvailable: (v) => `patch ${v} ready`,
  eligibleAvailable: (v) => `pro ${v} ready`,
  upgradeRequired: (v) => `pro ${v} needs upgrade`,
  ready: 'installing',
  checking: 'checking',
  downloading: () => 'installing',
  patchBlocked: (v) => `patch ${v} blocked`,
  staged: 'installing',
  idle: 'idle',
  errorFallback: 'failed',
};

describe('updateStatusText optional labels', () => {
  it('names an ineligible patch with patchBlocked, and an eligible one with patchAvailable', () => {
    const patch = { kind: 'available', version: '0.1.1', tier: 'patch', eligible: false } as AutoUpdateStatus;
    expect(updateStatusText(patch, labels)).toBe('patch 0.1.1 blocked');
    expect(updateStatusText({ ...patch, eligible: true } as AutoUpdateStatus, labels)).toBe('patch 0.1.1 ready');
  });

  it('keeps the patchAvailable line for an ineligible patch when patchBlocked is unset', () => {
    const { patchBlocked: _unset, ...rest } = labels;
    const patch = { kind: 'available', version: '0.1.1', tier: 'patch', eligible: false } as AutoUpdateStatus;
    expect(updateStatusText(patch, rest)).toBe('patch 0.1.1 ready');
  });

  it('answers a staged update and an idle state with their labels, and an empty error with errorFallback', () => {
    expect(updateStatusText({ kind: 'staged', version: '0.1.1', tier: 'patch' }, labels)).toBe('installing');
    expect(updateStatusText({ kind: 'idle' }, labels)).toBe('idle');
    expect(updateStatusText({ kind: 'error', message: '' }, labels)).toBe('failed');
    expect(updateStatusText({ kind: 'error', message: 'disk full' }, labels)).toBe('disk full');
  });

  it('stays empty for a staged update or an idle state when those labels are unset', () => {
    const { staged: _s, idle: _i, ...rest } = labels;
    expect(updateStatusText({ kind: 'staged', version: '0.1.1', tier: 'patch' }, rest)).toBe('');
    expect(updateStatusText({ kind: 'idle' }, rest)).toBe('');
  });
});
