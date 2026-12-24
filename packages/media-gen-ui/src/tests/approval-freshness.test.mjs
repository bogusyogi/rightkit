import test from 'node:test';
import assert from 'node:assert/strict';
import { STALE_SETTINGS_MESSAGE, isSettingsCurrent, trackPrompt } from '../views/panels/approval-settings.ts';
import { guardReason as imageGuard, settingsKey as imageKey } from '../views/panels/image-quality.ts';
import { guardReason as videoGuard, settingsKey as videoKey } from '../views/panels/video-quality.ts';

const route = { provider: 'fal', model: 'model-cheap' };

const imageForm = (over = {}) => ({
  brand: 'NA',
  intent: 'mid',
  contract: '',
  aspect: '1:1',
  projectSlug: 'session',
  recipes: {},
  seed: '',
  steps: '',
  guidance: '',
  negative: '',
  ...over
});

const approvedImage = {
  ok: true,
  draft: { draft_id: 'd1', status: 'approved', warnings: [], request: {} },
  generate: { kind: 'image', prompt: 'rendered prompt', params: { seed: 7 }, contract: 'c' }
};

test('approval freshness: equal settings are current, any difference is not', () => {
  assert.equal(isSettingsCurrent(null, 'k'), false);
  assert.equal(isSettingsCurrent('k', 'k'), true);
  assert.equal(isSettingsCurrent('k', 'k2'), false);
  assert.match(STALE_SETTINGS_MESSAGE, /Run the preflight again/);
});

test('image: changing any approved setting after approval blocks Generate', () => {
  const base = imageForm();
  const draftSettings = imageKey(base, 'a fox', route);
  const changes = [
    { intent: 'high' },
    { brand: 'OTHER' },
    { contract: 'other-model' },
    { aspect: '16:9' },
    { projectSlug: 'other' },
    { recipes: { lens: 'wide' } },
    { seed: '42' },
    { steps: '30' },
    { guidance: '7' },
    { negative: 'blurry' }
  ];
  for (const change of changes) {
    const settings = imageKey(imageForm(change), 'a fox', route);
    const reason = imageGuard({ enabled: true, draft: {}, approved: approvedImage, prompt: approvedImage.generate.prompt, settings, draftSettings });
    assert.equal(reason, STALE_SETTINGS_MESSAGE, JSON.stringify(change));
  }
});

test('image: an approval with unchanged settings still unlocks Generate', () => {
  const settings = imageKey(imageForm(), 'a fox', route);
  assert.equal(imageGuard({ enabled: true, draft: {}, approved: approvedImage, prompt: approvedImage.generate.prompt, settings, draftSettings: settings }), null);
});

test('image: a typed prompt change before approval makes the draft stale, not approvable', () => {
  const draftSettings = imageKey(imageForm(), 'a fox', route);
  const settings = imageKey(imageForm(), 'a dog', route);
  assert.equal(imageGuard({ enabled: true, draft: {}, approved: null, prompt: 'a dog', settings, draftSettings }), STALE_SETTINGS_MESSAGE);
});

test('image: switching to a dearer model after approval blocks Generate', () => {
  const draftSettings = imageKey(imageForm(), 'a fox', route);
  const settings = imageKey(imageForm(), 'a fox', { provider: 'fal', model: 'model-dear' });
  assert.equal(imageGuard({ enabled: true, draft: {}, approved: approvedImage, prompt: approvedImage.generate.prompt, settings, draftSettings }), STALE_SETTINGS_MESSAGE);
  const providerSettings = imageKey(imageForm(), 'a fox', { provider: 'other', model: 'model-cheap' });
  assert.notEqual(providerSettings, draftSettings);
});

test('video: switching provider or model after approval blocks Generate', () => {
  const shot = (over = {}) => ({ venture: 'v', projectSlug: 's', provider: 'fal', model: 'cheap', prompt: 'a car', template: '', overrides: null, cameraMove: '', adPattern: '', recipes: {}, continuityLocks: [], startFrame: '', endFrame: '', aspect: '9:16', duration: '4', resolution: '', cinemaStudio: false, ...over });
  const draftSettings = videoKey(shot(), '');
  const draft = { engine_request: { provider: 'fal', model: 'dear', prompt: 'a car' }, approval: { required: true, approved: true } };
  const dearModel = videoKey(shot({ model: 'dear' }), '');
  assert.equal(videoGuard({ enabled: true, draft, provider: 'fal', model: 'dear', prompt: 'a car', settings: dearModel, draftSettings }), STALE_SETTINGS_MESSAGE);
  const otherProvider = videoKey(shot({ provider: 'other' }), '');
  assert.notEqual(otherProvider, draftSettings);
});

test('image: the gate off never blocks', () => {
  assert.equal(imageGuard({ enabled: false, draft: {}, approved: null, prompt: '', settings: 'x', draftSettings: 'y' }), null);
});

test('video: changing template, overrides, camera move, frames, aspect, duration, resolution or cinema after approval blocks Generate', () => {
  const form = (over = {}) => ({
    venture: 'v',
    projectSlug: 's',
    provider: 'fal',
    model: 'm',
    prompt: 'a car',
    template: 'tpl',
    overrides: null,
    cameraMove: '',
    adPattern: '',
    recipes: {},
    continuityLocks: [],
    startFrame: '',
    endFrame: '',
    aspect: '9:16',
    duration: '4',
    resolution: '',
    cinemaStudio: false,
    ...over
  });
  const draftSettings = videoKey(form(), '');
  const draft = { engine_request: { provider: 'fal', model: 'm', prompt: 'a car' }, approval: { required: true, approved: true } };
  const ok = videoGuard({ enabled: true, draft, provider: 'fal', model: 'm', prompt: 'a car', settings: draftSettings, draftSettings });
  assert.equal(ok, null);
  const changes = [
    [form({ template: 'other' }), ''],
    [form({ overrides: { role_blocking: {} } }), '{"role_blocking":{}}'],
    [form({ cameraMove: 'dolly' }), ''],
    [form({ startFrame: 'https://f/1.png' }), ''],
    [form({ endFrame: 'https://f/2.png' }), ''],
    [form({ aspect: '16:9' }), ''],
    [form({ duration: '8' }), ''],
    [form({ resolution: '1080p' }), ''],
    [form({ cinemaStudio: true }), ''],
    [form(), '{ "half": '],
  ];
  for (const [f, raw] of changes) {
    const settings = videoKey(f, raw);
    assert.equal(
      videoGuard({ enabled: true, draft, provider: 'fal', model: 'm', prompt: 'a car', settings, draftSettings }),
      STALE_SETTINGS_MESSAGE,
      JSON.stringify(f) + raw
    );
  }
});

test('video: a model change is still reported as a model change first', () => {
  const draft = { engine_request: { provider: 'fal', model: 'm', prompt: 'p' }, approval: { required: true, approved: true } };
  assert.match(videoGuard({ enabled: true, draft, provider: 'fal', model: 'other', prompt: 'p', settings: 'a', draftSettings: 'b' }), /model changed/);
});

test('a preflight run again after approval is previewed with the typed prompt and can be approved', () => {
  let memory = trackPrompt({ typed: '', rendered: null }, 'a fox');
  // Approval writes the rendered prompt into the composer.
  memory = trackPrompt({ ...memory, rendered: 'rendered prompt' }, 'rendered prompt');
  assert.equal(memory.typed, 'a fox');
  // The next preflight drops the approval; the composer still shows the rendered prompt.
  const draftSettings = imageKey(imageForm(), memory.typed, route);
  memory = trackPrompt(memory, 'rendered prompt');
  const settings = imageKey(imageForm(), memory.typed, route);
  assert.equal(memory.typed, 'a fox');
  assert.equal(imageGuard({ enabled: true, draft: {}, approved: null, prompt: 'rendered prompt', settings, draftSettings }), 'Approve the preflight to unlock Generate.');
});

test('an edit of the rendered prompt becomes the typed prompt, and stays it', () => {
  let memory = trackPrompt({ typed: 'a fox', rendered: 'rendered prompt' }, 'rendered prompt, at dusk');
  assert.deepEqual(memory, { typed: 'rendered prompt, at dusk', rendered: null });
  memory = trackPrompt(memory, 'rendered prompt');
  assert.equal(memory.typed, 'rendered prompt');
});

