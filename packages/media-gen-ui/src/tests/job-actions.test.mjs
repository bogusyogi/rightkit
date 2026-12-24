import test from 'node:test';
import assert from 'node:assert/strict';
import {
  STALE_MS,
  STORED_REQUEST_UNREADABLE,
  markResumed,
  observeJobs,
  resumeJob,
  retryJob,
  staleJobKeys,
  storedRequest,
  submitWithUploadConsent,
  JOB_NOT_RETRYABLE
} from '../lib/job-actions.ts';

const UPLOAD_REFUSAL = Object.assign(new Error('upload_confirmation_required: local files'), { code: 'upload_confirmation_required' });
const isConsentRefusal = (e) => e?.code === 'upload_confirmation_required';

const storedJob = (over = {}) => ({
  job_id: 'job-1',
  status: 'failed',
  request: { kind: 'image', provider: 'fal', model: 'flux-old', prompt: 'a red fox', params: { size: '1024' } },
  ...over
});

test('storedRequest reads the failed job record, and refuses an unreadable one', () => {
  assert.deepEqual(storedRequest(storedJob()), { kind: 'image', provider: 'fal', model: 'flux-old', prompt: 'a red fox', params: { size: '1024' } });
  assert.equal(storedRequest({ job_id: 'x', status: 'failed' }), null);
  assert.equal(storedRequest(storedJob({ request: { kind: 'poem', provider: 'fal', model: 'm', prompt: 'p' } })), null);
  assert.equal(storedRequest(storedJob({ request: { kind: 'image', provider: 'fal', model: 'm' } })), null);
});

test('retry submits the failed job stored model, not the model selected now', async () => {
  const sent = [];
  const ok = await retryJob(
    { jobId: 'job-1', label: 'Fox', aspect: '1:1' },
    {
      fetchStatus: async () => storedJob(),
      submit: async (request, label, aspect, refusal) => {
        sent.push({ request, label, aspect, refusal });
        return { job_id: 'job-2' };
      },
      newRequestId: () => 'req-new',
      isConsentRefusal,
      agree: async () => assert.fail('no consent asked for a request without local files')
    }
  );
  assert.equal(ok, true);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].request.model, 'flux-old');
  assert.equal(sent[0].request.request_id, 'req-new');
  assert.equal(sent[0].label, 'Fox');
  assert.equal(sent[0].aspect, '1:1');
  assert.equal(sent[0].refusal, undefined);
});

test('retry of a job with local images asks, then runs with the refusal as approval (no dead end)', async () => {
  const calls = [];
  let asked = 0;
  const ok = await retryJob(
    { jobId: 'job-1', label: 'Fox' },
    {
      fetchStatus: async () => storedJob(),
      submit: async (request, label, aspect, refusal) => {
        calls.push(refusal);
        if (refusal === undefined) throw UPLOAD_REFUSAL;
        return { job_id: 'job-2' };
      },
      newRequestId: () => 'req-1',
      isConsentRefusal,
      agree: async (refusal) => {
        asked += 1;
        assert.equal(refusal, UPLOAD_REFUSAL);
        return true;
      }
    }
  );
  assert.equal(ok, true);
  assert.equal(asked, 1);
  assert.deepEqual(calls, [undefined, UPLOAD_REFUSAL]);
});

test('retry that the user declines sends nothing more', async () => {
  let submits = 0;
  const ok = await retryJob(
    { jobId: 'job-1', label: 'Fox' },
    {
      fetchStatus: async () => storedJob(),
      submit: async () => {
        submits += 1;
        throw UPLOAD_REFUSAL;
      },
      newRequestId: () => 'req-1',
      isConsentRefusal,
      agree: async () => false
    }
  );
  assert.equal(ok, false);
  assert.equal(submits, 1);
});

test('retry of an unreadable stored request fails with the regenerate message and submits nothing', async () => {
  let submits = 0;
  await assert.rejects(
    retryJob(
      { jobId: 'job-1', label: 'Fox' },
      {
        fetchStatus: async () => ({ job_id: 'job-1', status: 'failed' }),
        submit: async () => {
          submits += 1;
        },
        newRequestId: () => 'req',
        isConsentRefusal,
        agree: async () => true
      }
    ),
    { message: STORED_REQUEST_UNREADABLE }
  );
  assert.equal(submits, 0);
});

test('a non-consent submit error propagates and is not asked about', async () => {
  const other = new Error('engine down');
  await assert.rejects(
    submitWithUploadConsent(
      async () => {
        throw other;
      },
      { isConsentRefusal, agree: async () => assert.fail('must not ask') }
    ),
    (e) => e === other
  );
});

test('an approved consent refusal that is refused again propagates instead of looping', async () => {
  let n = 0;
  await assert.rejects(
    submitWithUploadConsent(
      async () => {
        n += 1;
        throw UPLOAD_REFUSAL;
      },
      { isConsentRefusal, agree: async () => true }
    ),
    (e) => e === UPLOAD_REFUSAL
  );
  assert.equal(n, 2);
});

test('liveness: a cloud job with no change for the stale window is stale; a change resets it', () => {
  const seen = new Map();
  const job = (over = {}) => ({ key: 'cloud:1', source: 'cloud', active: true, status: 'running', stage: 'polling', stageMessage: null, progress: 0.2, assets: [], ...over });
  observeJobs(seen, [job()], 1000);
  assert.equal(staleJobKeys(seen, [job()], 1000 + STALE_MS - 1).size, 0);
  assert.equal(staleJobKeys(seen, [job()], 1000 + STALE_MS).has('cloud:1'), true);
  observeJobs(seen, [job({ progress: 0.3 })], 1000 + STALE_MS);
  assert.equal(staleJobKeys(seen, [job({ progress: 0.3 })], 1000 + STALE_MS + 1).size, 0);
});

test('liveness: local and inactive jobs are never stale; a resumed job is fresh again', () => {
  const seen = new Map();
  const local = { key: 'local:1', source: 'local', active: true, status: 'running', stage: null, stageMessage: null, progress: null, assets: [] };
  const done = { key: 'cloud:2', source: 'cloud', active: false, status: 'succeeded', stage: null, stageMessage: null, progress: null, assets: [] };
  observeJobs(seen, [local, done], 0);
  assert.equal(staleJobKeys(seen, [local, done], STALE_MS * 10).size, 0);
  const cloud = { ...local, key: 'cloud:3', source: 'cloud' };
  observeJobs(seen, [cloud], 0);
  assert.equal(staleJobKeys(seen, [cloud], STALE_MS).has('cloud:3'), true);
  markResumed(seen, 'cloud:3', STALE_MS);
  assert.equal(staleJobKeys(seen, [cloud], STALE_MS + 1).size, 0);
});

test('resume runs the job, marks it fresh, then refreshes history, in that order', async () => {
  const order = [];
  await resumeJob('job-9', {
    run: async (id) => {
      order.push(`run:${id}`);
    },
    markResumed: () => order.push('mark'),
    refresh: async () => {
      order.push('refresh');
    }
  });
  assert.deepEqual(order, ['run:job-9', 'mark', 'refresh']);
});

test('resume that the engine refuses does not mark the job fresh', async () => {
  const order = [];
  await assert.rejects(
    resumeJob('job-9', {
      run: async () => {
        throw new Error('no runner');
      },
      markResumed: () => order.push('mark'),
      refresh: async () => order.push('refresh')
    })
  );
  assert.deepEqual(order, []);
});

const retryDeps = (status, submit) => ({
  fetchStatus: async () => storedJob({ status }),
  submit,
  newRequestId: () => 'new-id',
  isConsentRefusal,
  agree: async () => true
});

test('retry refuses a job the engine does not record as failed or cancelled, and submits nothing', async () => {
  for (const status of ['outcome_unknown', 'queued', 'running', 'succeeded']) {
    let submits = 0;
    await assert.rejects(
      retryJob({ jobId: 'job-1', label: 'Fox' }, retryDeps(status, async () => (submits += 1))),
      { message: JOB_NOT_RETRYABLE },
      status
    );
    assert.equal(submits, 0, status);
  }
});

test('a second retry of a job while the first is being sent submits nothing', async () => {
  let submits = 0;
  let release;
  const sending = new Promise((resolve) => (release = resolve));
  const deps = retryDeps('failed', async () => {
    submits += 1;
    await sending;
  });
  const first = retryJob({ jobId: 'job-1', label: 'Fox' }, deps);
  assert.equal(await retryJob({ jobId: 'job-1', label: 'Fox' }, deps), false);
  release();
  assert.equal(await first, true);
  assert.equal(submits, 1);
  // Once it has finished, a deliberate retry runs again.
  assert.equal(await retryJob({ jobId: 'job-1', label: 'Fox' }, deps), true);
  assert.equal(submits, 2);
});

