import test from 'node:test';
import assert from 'node:assert/strict';
import { cancelPatch, cloudPollFailurePatch, jobIsActive, withSubmitted } from '../lib/app-state.tsx';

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

test('a cancel the provider did not confirm leaves the job held, not cancelled', () => {
  const patch = cancelPatch({ job_id: '1', status: 'outcome_unknown', error_code: 'outcome_unknown', error_message: 'may still charge', error: 'outcome_unknown: may still charge' });
  assert.equal(patch.status, 'outcome_unknown');
  assert.equal(patch.errorCode, 'outcome_unknown');
});

test('a cancel marks the job cancelled only when the engine record says so', () => {
  assert.deepEqual(cancelPatch({ job_id: '1', status: 'cancelled' }), { status: 'cancelled' });
  // Finished or still running: the poller reads it, so the row stays active here.
  assert.deepEqual(cancelPatch({ job_id: '1', status: 'succeeded' }), {});
  assert.deepEqual(cancelPatch({ job_id: '1' }), {});
});

test('a job the engine already had is not listed with the new request model and prompt', () => {
  assert.deepEqual(withSubmitted([], { ...cloudJob, deduplicated: true }), []);
  assert.deepEqual(withSubmitted([], cloudJob), [cloudJob]);
});
