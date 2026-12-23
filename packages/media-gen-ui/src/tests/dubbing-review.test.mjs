import test from 'node:test';
import assert from 'node:assert/strict';
import { checkDubbingLanguages, dubMaxTempoOf, PIPELINE_TEMPLATES } from '../lib/pipeline-workflows.ts';

test('the dubbing language contract: explicit, different, and passthrough only for a media test', () => {
  assert.equal(checkDubbingLanguages({ source_lang: 'en', target_lang: 'EN' })?.code, 'dubbing_same_language');
  assert.equal(checkDubbingLanguages({ source_lang: 'en', target_lang: 'en', passthrough: true }), null);
  assert.equal(checkDubbingLanguages({ source_lang: 'en', target_lang: 'en', passthrough: 'yes' }), null);
  assert.equal(checkDubbingLanguages({ source_lang: 'en' })?.code, 'invalid_input');
  assert.equal(checkDubbingLanguages({ source_lang: 'en', target_lang: 'fr' }), null);
});

test('the dubbing template runs the engine order: dub, dub_plan, srt_export, compose', () => {
  const tpl = PIPELINE_TEMPLATES.find((t) => t.id === 'opencreator_dubbing');
  assert.deepEqual(tpl.steps.map((s) => s.id), ['transcribe', 'translate', 'dub', 'dub_plan', 'srt_export', 'compose']);
  const plan = tpl.steps.find((s) => s.id === 'dub_plan');
  assert.deepEqual(plan.depends_on, ['dub']);
  assert.equal(plan.native, 'dub_plan');
  assert.equal(plan.retry.max_attempts, 6);
  assert.deepEqual(tpl.steps.find((s) => s.id === 'srt_export').depends_on, ['dub_plan']);
  assert.deepEqual(tpl.steps.find((s) => s.id === 'compose').depends_on, ['srt_export', 'dub_plan']);
  for (const key of ['source_lang', 'target_lang', 'passthrough', 'original_audio', 'max_tempo', 'allow_shift', 'min_gap_ms']) {
    assert.ok(tpl.inputs.includes(key), `template input ${key}`);
  }
});

test('the speed-up limit a run carries defaults to 1.15 and reads a typed or numeric value', () => {
  assert.equal(dubMaxTempoOf({}), 1.15);
  assert.equal(dubMaxTempoOf({ max_tempo: '' }), 1.15);
  assert.equal(dubMaxTempoOf({ max_tempo: '1.3' }), 1.3);
  assert.equal(dubMaxTempoOf({ max_tempo: 1.25 }), 1.25);
});
