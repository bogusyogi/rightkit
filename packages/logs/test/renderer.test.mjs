import { test } from 'node:test';
import assert from 'node:assert/strict';
import { installRendererLogging } from '../dist/renderer.js';

test('the start and each failure are logged without their content, and installed once', () => {
  const logged = [];
  const listeners = new Map();
  const target = { addEventListener: (type, listener) => listeners.set(type, listener) };
  const logs = { info: (event, fields) => logged.push([event, fields]), error: (event, fields) => logged.push([event, fields]) };
  installRendererLogging(logs, target);
  installRendererLogging(logs, target);
  listeners.get('error')({ message: 'private' });
  listeners.get('unhandledrejection')({ reason: 'private' });
  assert.deepEqual(logged, [
    ['app_started', { surface: 'renderer' }],
    ['renderer_error', { surface: 'renderer', kind: 'uncaught' }],
    ['renderer_error', { surface: 'renderer', kind: 'rejection' }],
  ]);
});
