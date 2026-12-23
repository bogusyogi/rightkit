import { test } from 'node:test';
import assert from 'node:assert/strict';
import { tauriUpdateCheck } from '../dist/tauri-check.js';

test('no update is null', async () => {
  assert.equal(await tauriUpdateCheck(async () => null)(), null);
});

test('an update keeps its version and manifest, and installs on its own object', async () => {
  const update = { version: '1.2.3', rawJson: { tier: 'patch' }, installed: 0, async downloadAndInstall() { this.installed += 1; } };
  const found = await tauriUpdateCheck(async () => update)();
  assert.deepEqual([found.version, found.rawJson], ['1.2.3', { tier: 'patch' }]);
  await found.downloadAndInstall();
  assert.equal(update.installed, 1);
});
