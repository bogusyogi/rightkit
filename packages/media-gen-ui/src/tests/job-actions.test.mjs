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
  JOB_NOT_RETRYABLE,
  resendJob,
  sendOnce,
  retryLocalJob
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
        return { jobId: 'job-2' };
      },
      isConsentRefusal,
      agree: async () => assert.fail('no consent asked for a request without local files')
    }
  );
  assert.equal(ok, true);
  assert.equal(sent.length, 1);
  assert.equal(sent[0].request.model, 'flux-old');
  // Made from the newest job of the line, so sending it twice finds the same job.
  assert.equal(sent[0].request.request_id, 'resend-job-1');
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
        return { jobId: 'job-2' };
      },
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
  isConsentRefusal,
  agree: async () => true
});

test('retry refuses a job the engine does not record as failed or cancelled, and submits nothing', async () => {
  for (const status of ['outcome_unknown', 'queued', 'running', 'succeeded']) {
    let submits = 0;
    await assert.rejects(
      // An id no other test has sent again, so the refusal comes from this job's own status.
      retryJob({ jobId: `own-${status}`, label: 'Fox' }, retryDeps(status, async () => (submits += 1))),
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
    return { jobId: 'flight-2' };
  });
  const first = retryJob({ jobId: 'flight-1', label: 'Fox' }, deps);
  assert.equal(await retryJob({ jobId: 'flight-1', label: 'Fox' }, deps), false);
  release();
  assert.equal(await first, true);
  assert.equal(submits, 1);
});

test('after a retry returns, the job is not sent again until the new job fails or is cancelled', async () => {
  const states = { 'paid-1': 'failed' };
  let submits = 0;
  const deps = {
    ...retryDeps('failed', async () => {
      const jobId = `paid-${(submits += 1) + 1}`;
      states[jobId] = 'running';
      return { jobId };
    }),
    fetchStatus: async (id) => storedJob({ job_id: id, status: states[id] })
  };
  const retry = (jobId) => retryJob({ jobId, label: 'Fox' }, deps);
  assert.equal(await retry('paid-1'), true);
  for (const status of ['queued', 'running', 'outcome_unknown', 'succeeded']) {
    states['paid-2'] = status;
    await assert.rejects(retry('paid-1'), { message: JOB_NOT_RETRYABLE }, status);
  }
  assert.equal(submits, 1);
  states['paid-2'] = 'failed';
  assert.equal(await retry('paid-2'), true);
  // paid-2 failed, but its own retry is running: the first row stays refused.
  await assert.rejects(retry('paid-1'), { message: JOB_NOT_RETRYABLE });
  assert.equal(submits, 2);
  states['paid-3'] = 'cancelled';
  assert.equal(await retry('paid-1'), true);
  assert.equal(submits, 3);
});

test('a fallback is remembered for its failed job: a second click or a retry sends nothing', async () => {
  let submits = 0;
  const send = async () => {
    submits += 1;
    return { jobId: 'fall-2' };
  };
  const fetchStatus = async (id) => storedJob({ job_id: id, status: id === 'fall-2' ? 'queued' : 'failed' });
  assert.deepEqual(await resendJob('fall-1', fetchStatus, send), { jobId: 'fall-2' });
  await assert.rejects(resendJob('fall-1', fetchStatus, send), { message: JOB_NOT_RETRYABLE });
  await assert.rejects(retryJob({ jobId: 'fall-1', label: 'Fox' }, { ...retryDeps('failed', send), fetchStatus }), { message: JOB_NOT_RETRYABLE });
  assert.equal(submits, 1);
});

test('a local job is run again on this computer with its model, prompt and size', async () => {
  const profile = { id: 'sdxl', defaults: { width: 512, height: 512 } };
  const calls = [];
  const submit = async (...args) => calls.push(args);
  assert.equal(await retryLocalJob({ model: 'sdxl', prompt: 'a fox', aspect: '1344x768' }, [profile], submit), true);
  assert.equal(await retryLocalJob({ model: 'sdxl', prompt: 'a fox' }, [profile], submit), true);
  assert.equal(await retryLocalJob({ model: 'gone', prompt: 'a fox' }, [profile], submit), false);
  assert.deepEqual(calls, [
    [profile, 'a fox', 1344, 768],
    [profile, 'a fox', 512, 512]
  ]);
});

// The engine's rule for `generate`: a known request id answers with that job, whatever the request says.
const engine = (prefix) => {
  const states = {};
  const requests = {};
  const ids = new Map();
  let made = 0;
  return {
    states,
    made: () => made,
    fetchStatus: async (id) => storedJob({ job_id: id, status: states[id] ?? 'failed', ...(requests[id] ? { request: requests[id] } : {}) }),
    // The answer carries what was asked for, as the app's submit does.
    submit: async (requestId, request = storedJob().request) => {
      const known = ids.get(requestId);
      if (known) return { ...request, jobId: known, status: states[known], deduplicated: true };
      const jobId = `${prefix}-${(made += 1)}`;
      ids.set(requestId, jobId);
      requests[jobId] = request;
      states[jobId] = 'submitted';
      return { ...request, jobId, status: 'submitted' };
    }
  };
};
const retryOn = (e, jobId, lose = false) =>
  retryJob(
    { jobId, label: 'Fox' },
    {
      ...retryDeps('failed', async (request) => {
        const answer = await e.submit(request.request_id, request);
        if (lose) throw new Error('answer lost');
        return answer;
      }),
      fetchStatus: e.fetchStatus
    }
  );

test('a retry whose answer was lost finds its job instead of paying again, and follows it once it fails', async () => {
  const e = engine('lost');
  await assert.rejects(retryOn(e, 'lost-a', true), /answer lost/);
  // The same click again, as after a restart: the line holds only the first job.
  assert.equal(await retryOn(e, 'lost-a'), true);
  assert.equal(e.made(), 1);
  await assert.rejects(retryOn(e, 'lost-a'), { message: JOB_NOT_RETRYABLE });
  e.states['lost-1'] = 'failed';
  assert.equal(await retryOn(e, 'lost-a'), true);
  assert.equal(e.made(), 2);
});

test('a retry that is handed back an earlier job that has since failed sends the next one', async () => {
  const e = engine('old');
  await e.submit('resend-old-a');
  e.states['old-1'] = 'failed';
  assert.equal(await retryOn(e, 'old-a'), true);
  assert.equal(e.made(), 2);
  assert.equal(e.states['old-2'], 'submitted');
});

test('a retry and a repeated Run see each other: one pending job per line', async () => {
  const done = (status) => ['complete', 'failed', 'cancelled'].includes(status);
  const e = engine('line');
  const run = (ids) => resendJob(ids, e.fetchStatus, e.submit, done);
  // A failed, Retry sends line-1: the Run repeating A is refused while it runs.
  assert.equal(await retryOn(e, 'line-a'), true);
  await assert.rejects(run(['line-a']), { message: JOB_NOT_RETRYABLE });
  // It failed and the Run sends line-2: Retry on A is refused while that runs.
  e.states['line-1'] = 'failed';
  assert.equal((await run(['line-a'])).jobId, 'line-2');
  await assert.rejects(retryOn(e, 'line-a'), { message: JOB_NOT_RETRYABLE });
  // A finished job may be run again, not retried.
  e.states['line-2'] = 'complete';
  assert.equal((await run(['line-a', 'line-2'])).jobId, 'line-3');
  await assert.rejects(retryOn(e, 'line-a'), { message: JOB_NOT_RETRYABLE });
  assert.equal(e.made(), 3);
});

test('a request is sent under the same id until the engine answers', async () => {
  const request = { kind: 'music', provider: 'fal', model: 'm', prompt: 'once', params: {} };
  const ids = [];
  let next = 0;
  const newId = () => `id-${(next += 1)}`;
  const send = (fail) => async (sent) => {
    ids.push(sent.request_id);
    if (fail) throw new Error('answer lost');
  };
  await assert.rejects(sendOnce(request, newId, send(true)), /answer lost/);
  await sendOnce(request, newId, send(false));
  await sendOnce(request, newId, send(false));
  assert.deepEqual(ids, ['id-1', 'id-1', 'id-2']);
});

test('after a restart, a retry handed the fallback job is refused, not counted as sent', async () => {
  const e = engine('voice');
  await e.submit('resend-voice-j1', { kind: 'voice', provider: 'wavespeed', model: 'turbo', prompt: 'a red fox' });
  e.states['voice-1'] = 'complete';
  await assert.rejects(retryOn(e, 'voice-j1'), { message: JOB_NOT_RETRYABLE });
  assert.equal(e.made(), 1);
});

test('a run handed another run of the same line is refused; the next click sends it', async () => {
  const e = engine('avatar');
  const done = (status) => ['complete', 'failed', 'cancelled'].includes(status);
  const run = (prompt) => {
    const request = { kind: 'avatar', provider: 'heygen', model: 'a', prompt, params: {} };
    return resendJob(['avatar-a', 'avatar-b'], e.fetchStatus, (requestId) => e.submit(requestId, request), done);
  };
  await e.submit('resend-avatar-b', { kind: 'avatar', provider: 'heygen', model: 'a', prompt: 'hello', params: {} });
  e.states['avatar-1'] = 'complete';
  await assert.rejects(run('bye'), { message: JOB_NOT_RETRYABLE });
  assert.equal(e.made(), 1);
  assert.equal((await run('bye')).jobId, 'avatar-2');
});

test('a declined upload keeps the id of the send whose answer was lost', async () => {
  const request = { kind: 'music', provider: 'fal', model: 'm', prompt: 'declined', params: {} };
  const ids = [];
  let next = 0;
  const newId = () => `id-${(next += 1)}`;
  const send = (outcome) => async (sent) => {
    ids.push(sent.request_id);
    if (outcome === 'lost') throw new Error('answer lost');
    return outcome === 'declined' ? null : { jobId: 'job-1' };
  };
  await assert.rejects(sendOnce(request, newId, send('lost')), /answer lost/);
  assert.equal(await sendOnce(request, newId, send('declined')), null);
  await sendOnce(request, newId, send('sent'));
  assert.deepEqual(ids, ['id-1', 'id-1', 'id-1']);
});

test('a failed job handed back for a lost answer is sent again under a new id', async () => {
  const request = { kind: 'music', provider: 'fal', model: 'm', prompt: 'dead', params: {} };
  const ids = [];
  let next = 0;
  const newId = () => `id-${(next += 1)}`;
  const send = async (sent) => {
    ids.push(sent.request_id);
    if (ids.length === 1) throw new Error('answer lost');
    return ids.length === 2 ? { jobId: 'job-1', status: 'failed', deduplicated: true } : { jobId: 'job-2', status: 'queued' };
  };
  await assert.rejects(sendOnce(request, newId, send), /answer lost/);
  assert.equal((await sendOnce(request, newId, send)).jobId, 'job-2');
  assert.deepEqual(ids, ['id-1', 'id-1', 'id-2']);
});
