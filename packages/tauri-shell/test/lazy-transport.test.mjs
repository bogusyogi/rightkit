import { test } from 'node:test';
import assert from 'node:assert/strict';
import { lazyTauriTransport } from '../dist/index.js';

test('a transport builds outside Tauri and its calls reject', async () => {
  const transport = lazyTauriTransport();
  await assert.rejects(transport.invoke('any'), /not running inside a Tauri webview/);
  await assert.rejects(transport.listen('any', () => {}), /not running inside a Tauri webview/);
});

test("the host's own invoke is used as given", () => {
  const invoke = async () => 'mine';
  assert.equal(lazyTauriTransport({ invoke }).invoke, invoke);
});
