import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  compareHandlerLists,
  defaultsValueArgs,
  markdownHandlerUtis,
  matrixStatus,
  parseArgs,
  parseMatrixConfig,
  preferredHandlers,
  scenarioRequirements,
  validateScenarioEvidence,
} from './index.js';

const config = parseMatrixConfig({
  contract: 'test-contract',
  utis: ['net.example.markdown', 'io.example.markdown'],
  subject: { key: 'subject', label: 'Subject', path: '/Applications/Subject.app', bundleId: 'app.subject' },
  rival: { key: 'rival', label: 'Rival', path: '/Applications/Rival.app' },
});

const sha = 'a'.repeat(64);
const artifact = (version: string) => ({ path: '/Applications/Subject.app', version, sha256: sha });
const open = { fixturePath: '/tmp/a.md', appPath: '/Applications/Subject.app', bundleId: 'app.subject', observedAt: '2026-01-01T00:00:00Z' };

test('the default run is read-only and refuses state changes without --apply', () => {
  assert.throws(() => parseArgs(['--config', '/c.json', '--output', '/o.json', '--register', '/Applications/X.app']), /--apply is required/);
  assert.throws(() => parseArgs(['--config', '/c.json', '--output', '/o.json', '--reset']), /intentionally unsupported/);
  assert.throws(() => parseArgs(['--output', '/o.json']), /--config is required/);
  assert.throws(() => parseArgs(['--config', '/c.json', '--output', '/o.json', '--scenario', 'Z']), /--scenario must be/);
  const parsed = parseArgs(['--config', '/c.json', '--output', '/o.json']);
  assert.equal(parsed.apply, false);
  assert.equal(parsed.scenario, 'all');
});

test('the config is checked before use: keys, labels, UTIs and the two roles', () => {
  assert.throws(() => parseMatrixConfig({ contract: 'x', utis: [] }), /utis/);
  assert.throws(() => parseMatrixConfig({ ...config, subject: { ...config.subject, key: 'Bad Key' } }), /lowercase/);
  assert.throws(() => parseMatrixConfig({ ...config, rival: { ...config.rival, key: 'subject' } }), /different keys/);
});

test('markdown UTIs include the resolved UTI of the fixture once', () => {
  assert.deepEqual(markdownHandlerUtis(['a', 'b'], 'c'), ['a', 'b', 'c']);
  assert.deepEqual(markdownHandlerUtis(['a', 'b'], 'a'), ['a', 'b']);
  assert.deepEqual(markdownHandlerUtis(['a'], null), ['a']);
});

test('the preferred handler follows the editor role before the all-role fallback', () => {
  const state = {
    json: {
      LSHandlers: [
        { LSHandlerContentType: 'a', LSHandlerRoleAll: 'old.all' },
        { LSHandlerContentType: 'a', LSHandlerRoleAll: 'new.all', LSHandlerRoleEditor: 'new.editor' },
      ],
    },
  };
  const [first] = preferredHandlers(state, ['a']);
  assert.equal(first.preferredHandler, 'new.editor');
  const [viewerOnly] = preferredHandlers({ json: { LSHandlers: [{ LSHandlerContentType: 'b', LSHandlerRoleViewer: 'v' }] } }, ['b']);
  assert.equal(viewerOnly.preferredHandler, 'v');
});

test('defaults arguments encode nested LaunchServices handlers without a plist import', () => {
  assert.deepEqual(defaultsValueArgs([{ LSHandlerContentType: 'a', LSHandlerRoleAll: '-x', Count: 2, On: true }]), [
    '-array', '-dict', 'LSHandlerContentType', 'a', 'LSHandlerRoleAll', '-string', '-x', 'Count', '-int', '2', 'On', '-bool', 'true',
  ]);
});

test('restoration compares handler lists while ignoring key order', () => {
  assert.equal(compareHandlerLists([{ b: 1, a: 2 }], [{ a: 2, b: 1 }]), true);
  assert.equal(compareHandlerLists([{ a: 1 }], [{ a: 2 }]), false);
});

test('a stage passes only with the required event and open observation', () => {
  const evidence = {
    observedAt: '2026-01-01T00:00:00Z',
    before: { subject: { installed: false }, rival: { installed: false } },
    after: { subject: artifact('1.0') },
    events: [{ kind: 'install', path: '/Applications/Subject.app', observedAt: '2026-01-01T00:00:00Z' }],
    opens: [open],
  };
  assert.equal(validateScenarioEvidence(config, 'A', evidence).valid, true);
  const noEvent = { ...evidence, events: [] };
  assert.match(validateScenarioEvidence(config, 'A', noEvent).errors.join(';'), /observed event of kind install/);
  const wrongOpen = { ...evidence, opens: [{ ...open, bundleId: 'app.other' }] };
  assert.match(validateScenarioEvidence(config, 'A', wrongOpen).errors.join(';'), /open observation for app.subject/);
  const badSha = { ...evidence, after: { subject: { ...artifact('1.0'), sha256: 'xyz' } } };
  assert.match(validateScenarioEvidence(config, 'A', badSha).errors.join(';'), /after.subject artifact is incomplete/);
});

test('a subject update needs a version or binary delta', () => {
  const same = {
    observedAt: '2026-01-01T00:00:00Z',
    before: { subject: artifact('1.0'), rival: null, },
    after: { subject: artifact('1.0') },
    handlers: undefined,
    events: [{ kind: 'update', path: '/Applications/Subject.app', observedAt: '2026-01-01T00:00:00Z' }],
    opens: [open],
  };
  const withHandlers = { ...same, before: { ...same.before, handlers: [] }, after: { ...same.after, handlers: [] } };
  assert.match(validateScenarioEvidence(config, 'E', withHandlers).errors.join(';'), /update requires a version or binary SHA-256 delta/);
  const changed = { ...withHandlers, before: { subject: artifact('0.9'), handlers: [] } };
  assert.equal(validateScenarioEvidence(config, 'E', changed).errors.some((e) => e.includes('delta')), false);
});

test('without evidence a stage is never PASS, and a missing app is named', () => {
  const status = matrixStatus(config, 'A', {
    subject: { installed: false },
    rival: { installed: false },
    fixture: null,
    evidence: undefined,
  });
  assert.equal(status.status, 'NOT_RUN');
  assert.equal(status.reason, 'Subject is not installed; harness never installs apps');
  const ready = matrixStatus(config, 'B', { subject: { installed: true }, rival: { installed: true }, fixture: null, evidence: undefined });
  assert.equal(ready.status, 'READY_FOR_MANUAL');
});

test('scenario requirements name the configured roles and bundle id', () => {
  const requirements = scenarioRequirements(config);
  assert.ok(requirements.A!.required.includes('before.subject.installed=false'));
  assert.equal(requirements.A!.expectedOpenBundleId, 'app.subject');
  assert.equal(requirements.D!.expectedOpenBundleId, undefined);
});
