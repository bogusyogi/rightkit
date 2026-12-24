import test from 'node:test';
import assert from 'node:assert/strict';
import {
  VOICE_FALLBACK_AWAY_FROM,
  cloudRequest,
  displayName,
  isMediaKind,
  jobInputsFor,
  localImageSize,
  promptProblem,
  earlierRuns,
  rememberRun,
  runStep,
  submitErrorText,
  voiceFallback
} from '../lib/generate-form.ts';

test('a prompt is required except for input-driven kinds and an avatar driven by audio', () => {
  assert.equal(promptProblem({ kind: 'image', prompt: '   ', audioUrl: '' }), 'Describe what to generate first.');
  assert.equal(promptProblem({ kind: 'voice', prompt: '', audioUrl: '' }), 'Type the script to speak first.');
  assert.equal(promptProblem({ kind: 'image', prompt: ' a fox ', audioUrl: '' }), null);
  assert.equal(promptProblem({ kind: 'upscale', prompt: '', audioUrl: '' }), null);
  assert.equal(promptProblem({ kind: 'music', prompt: '', audioUrl: '' }), null);
  assert.equal(promptProblem({ kind: 'avatar', prompt: '', audioUrl: 'https://x/a.mp3' }), null);
  assert.equal(promptProblem({ kind: 'avatar', prompt: '', audioUrl: '  ' }), 'Describe what to generate first.');
});

test('isMediaKind covers the four input-driven kinds only', () => {
  for (const k of ['music', 'sfx', 'upscale', 'lipsync']) assert.equal(isMediaKind(k), true);
  for (const k of ['image', 'video', 'voice', 'avatar']) assert.equal(isMediaKind(k), false);
});

test('runStep: install first, then chat, then key, then submit by source', () => {
  const base = { source: 'cloud', needsInstall: false, hasProfile: false, localChatMode: false, keyReady: true };
  assert.equal(runStep({ ...base, source: 'local', needsInstall: true, hasProfile: true }), 'install');
  assert.equal(runStep({ ...base, source: 'local', needsInstall: true, hasProfile: false, localChatMode: true }), 'chat');
  assert.equal(runStep({ ...base, localChatMode: true, keyReady: false }), 'chat');
  assert.equal(runStep({ ...base, keyReady: false }), 'settings');
  assert.equal(runStep({ ...base, source: 'local', hasProfile: true }), 'submit-local');
  assert.equal(runStep({ ...base, source: 'local', hasProfile: false }), 'submit-cloud');
  assert.equal(runStep(base), 'submit-cloud');
});

test('localImageSize uses the fixed size for a known aspect, else the profile defaults', () => {
  assert.deepEqual(localImageSize('16:9', { width: 512, height: 512 }), [1344, 768]);
  assert.deepEqual(localImageSize('2:1', { width: 512, height: 640 }), [512, 640]);
});

test('cloudRequest trims the prompt and sends the kind name when the prompt is empty', () => {
  assert.deepEqual(cloudRequest({ kind: 'sfx', provider: 'p', model: 'm', prompt: '  ', params: { a: 1 } }), {
    kind: 'sfx',
    provider: 'p',
    model: 'm',
    prompt: 'sfx',
    params: { a: 1 }
  });
  assert.equal(cloudRequest({ kind: 'image', provider: 'p', model: 'm', prompt: ' fox ', params: {} }).prompt, 'fox');
});

test('jobInputsFor keeps upscale and lipsync inputs; other kinds keep none', () => {
  assert.deepEqual(jobInputsFor('upscale', { imageUrl: ' https://a/i.png ', videoUrl: '', audioUrl: '' }), ['https://a/i.png']);
  assert.deepEqual(jobInputsFor('lipsync', { imageUrl: '', videoUrl: 'https://a/v.mp4', audioUrl: ' ' }), ['https://a/v.mp4']);
  assert.equal(jobInputsFor('image', { imageUrl: 'x', videoUrl: 'y', audioUrl: 'z' }), null);
});

test('voice fallback picks the first voice route from another provider, in list order', () => {
  const models = [
    { kind: 'voice', provider: VOICE_FALLBACK_AWAY_FROM, model: 'v1', label: 'Voice One (beta)' },
    { kind: 'image', provider: 'fal', model: 'i1', label: 'Image' },
    { kind: 'voice', provider: 'other', model: 'v2', label: 'Voice Two (en)' }
  ];
  const r = voiceFallback(models, 'Hello');
  assert.equal(r.ok, true);
  assert.deepEqual(r.request, { kind: 'voice', provider: 'other', model: 'v2', prompt: 'Hello', params: {} });
  assert.equal(r.label, 'Voice Two');
});

test('voice fallback with no other voice route says so and sends nothing', () => {
  const r = voiceFallback([{ kind: 'voice', provider: VOICE_FALLBACK_AWAY_FROM, model: 'v1', label: 'V' }], 'Hi');
  assert.deepEqual(r, { ok: false, message: 'No voice model available' });
});

test('displayName drops a trailing parenthesised note and keeps a name that is only a note', () => {
  assert.equal(displayName('Flux Pro (fal)'), 'Flux Pro');
  assert.equal(displayName('(draft)'), '(draft)');
});

test('submitErrorText drops the engine code prefix', () => {
  assert.equal(submitErrorText('voice_unavailable: no route'), 'no route');
  assert.equal(submitErrorText('Plain message'), 'Plain message');
});

test('a second Run on the same kept inputs repeats the earlier one', () => {
  const run = (over = {}) => ({ kind: 'upscale', provider: 'fal', model: 'up', prompt: 'upscale', params: { image_url: 'https://x/a.png' }, ...over });
  const earlier = (request, prompt = '') => earlierRuns(request, { prompt, audioUrl: '' });
  assert.deepEqual(earlier(run()), []);
  // The typed note is cleared after the submit; the second click still sends the same input.
  rememberRun(run({ prompt: 'sharper' }), 'sharper', 'j1');
  assert.deepEqual(earlier(run()), ['j1']);
  assert.deepEqual(earlier(run(), 'sharper'), ['j1']);
  assert.deepEqual(earlier(run(), 'softer'), []);
  assert.deepEqual(earlier(run({ params: { image_url: 'https://x/b.png' } })), []);
});

test('typing a music or sound prompt again is a new Run; an empty second click is not', () => {
  for (const kind of ['music', 'sfx']) {
    const request = { kind, provider: 'fal', model: 'm', prompt: 'rain', params: {} };
    rememberRun(request, 'rain', `${kind}-1`);
    assert.deepEqual(earlierRuns(request, { prompt: 'rain', audioUrl: '' }), []);
    assert.deepEqual(earlierRuns({ ...request, prompt: kind }, { prompt: '', audioUrl: '' }), [`${kind}-1`]);
  }
});

test('a Run that needs a typed prompt is not held back: the prompt is cleared after each submit', () => {
  const request = { kind: 'image', provider: 'fal', model: 'm', prompt: 'a fox', params: {} };
  rememberRun(request, 'a fox', 'j2');
  assert.deepEqual(earlierRuns(request, { prompt: 'a fox', audioUrl: '' }), []);
});
