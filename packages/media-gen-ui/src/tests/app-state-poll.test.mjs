import test from 'node:test';
import assert from 'node:assert/strict';
import { cloudPollFailurePatch, jobIsActive } from '../lib/app-state.tsx';

const cloudJob = {
  key: 'cloud:j1', source: 'cloud', jobId: 'j1', kind: 'image', provider: 'p', model: 'm', label: 'm', prompt: '',
  estUsd: 1, status: 'running', progress: null, stage: 'polling', stageMessage: null, error: null, errorCode: null,
  errorMessage: null, assets: [], createdAt: 0
};

test('one failed status check leaves a paid cloud job active and polling', () => {
  const patch = cloudPollFailurePatch(new Error('network down'));
  assert.equal('status' in patch, false, 'the status is not changed');
  assert.ok(String(patch.errorMessage).includes('network down'));
  assert.equal(jobIsActive({ ...cloudJob, ...patch }), true);
});
