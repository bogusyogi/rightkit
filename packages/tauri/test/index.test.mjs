import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
  createCodeRightTauriClient,
  createHeardRightTauriClient,
  createMailRightTauriClient,
  createRightKitTauriClient,
  createScrapeRightTauriClient,
  createViewRightTauriClient,
  rightSuiteTauriAppConfigs,
  standardRightKitTauriCommands,
} from '../dist/index.js';

// Recorded webview invoke: every command and its arguments, in call order.
function recording(result = undefined) {
  const calls = [];
  const invoke = async (command, args) => {
    calls.push({ command, args });
    return typeof result === 'function' ? result(command) : result;
  };
  return { invoke, calls };
}

test('exposes no renderer licence storage surface or command configuration', () => {
  const { invoke } = recording();
  assert.equal('license' in createRightKitTauriClient({ invoke }), false);
  assert.equal('license' in standardRightKitTauriCommands, false);
  for (const app of Object.values(rightSuiteTauriAppConfigs)) {
    assert.equal('license' in app.commands, false);
    assert.equal('licenseSet' in app.argumentNames, false);
  }
  for (const createClient of [
    createViewRightTauriClient,
    createScrapeRightTauriClient,
    createHeardRightTauriClient,
    createMailRightTauriClient,
    createCodeRightTauriClient,
  ]) {
    assert.equal('license' in createClient({ invoke }), false);
  }
});

test('routes typed logs and diagnostics operations through one command map', async () => {
  const { invoke, calls } = recording((command) => (command === 'logs_collect' ? { files: [] } : undefined));
  const client = createRightKitTauriClient({
    invoke,
    commands: {
      logs: { write: 'logs_write', collect: 'logs_collect', clear: 'logs_clear' },
      diagnostics: { collect: 'diagnostics_collect', clear: 'diagnostics_clear' },
    },
  });

  await client.logs.write([{ event: 'opened' }]);
  assert.deepEqual(await client.logs.collect(), { files: [] });
  await client.logs.clear();
  await client.diagnostics.collect();
  await client.diagnostics.clear();

  assert.deepEqual(calls, [
    { command: 'logs_write', args: { events: [{ event: 'opened' }] } },
    { command: 'logs_collect', args: undefined },
    { command: 'logs_clear', args: undefined },
    { command: 'diagnostics_collect', args: undefined },
    { command: 'diagnostics_clear', args: undefined },
  ]);
});

test('fails closed when a required command name is empty', () => {
  assert.throws(
    () => createRightKitTauriClient({
      invoke: async () => undefined,
      commands: {
        logs: { write: '', collect: 'collect', clear: 'clear' },
        diagnostics: { collect: 'collect-diagnostics', clear: 'clear-diagnostics' },
      },
    }),
    /logs\.write/,
  );
});

test('supports app-specific Tauri argument names without duplicating the client', async () => {
  const { invoke, calls } = recording();
  const client = createRightKitTauriClient({
    invoke,
    commands: {
      logs: { write: 'write-logs', collect: 'collect-logs', clear: 'clear-logs' },
      diagnostics: { collect: 'collect-diagnostics', clear: 'clear-diagnostics' },
    },
    argumentNames: { logsWrite: 'batch' },
  });

  await client.logs.write(['opened']);

  assert.deepEqual(calls, [{ command: 'write-logs', args: { batch: ['opened'] } }]);
});

test('rejects renderer-side device get/set because it is not atomic', async () => {
  const { invoke, calls } = recording();
  const client = createRightKitTauriClient({ invoke });

  await assert.rejects(client.device.getOrCreate(), /atomic native/i);
  assert.deepEqual(calls, []);
});

test('uses a no-argument atomic command so the native host owns device creation', async () => {
  const { invoke, calls } = recording('device-from-keyring');
  const client = createRightKitTauriClient({ invoke, deviceGetOrCreate: { command: 'secure_device_id_get_or_create' } });

  assert.equal(await client.device.getOrCreate(), 'device-from-keyring');
  assert.deepEqual(calls, [{ command: 'secure_device_id_get_or_create', args: undefined }]);
});

test('composes the shared updater client without creating a second policy runtime', async () => {
  const updates = {
    checkOnce: async () => ({ kind: 'up_to_date' }),
    installAvailable: async () => ({ kind: 'up_to_date' }),
  };
  const client = createRightKitTauriClient({ invoke: async () => undefined, updates });

  assert.deepEqual(await client.updates?.checkOnce(), { kind: 'up_to_date' });
  assert.equal(client.updates, updates);
});

test('deprecated viewright constructor executes the shared standard command map with atomic device identity', async () => {
  const { invoke, calls } = recording();
  const client = createViewRightTauriClient({ invoke });

  await client.logs.write(['opened']);
  await client.logs.collect();
  await client.logs.clear();
  await client.diagnostics.collect();
  await client.diagnostics.clear();
  await client.device.getOrCreate();

  assert.deepEqual(calls, [
    { command: 'rightkit_logs_write', args: { events: ['opened'] } },
    { command: 'rightkit_logs_collect', args: undefined },
    { command: 'rightkit_logs_clear', args: undefined },
    { command: 'collect_diagnostics', args: undefined },
    { command: 'clear_diagnostic_logs', args: undefined },
    { command: 'secure_device_id_get_or_create', args: undefined },
  ]);
});

test('executes the HeardRight fixture with atomic native device identity', async () => {
  const { invoke, calls } = recording();
  const client = createHeardRightTauriClient({ invoke });

  await client.device.getOrCreate();
  await client.logs.write(['opened']);
  await client.logs.collect();
  await client.logs.clear();
  await client.diagnostics.collect();
  await client.diagnostics.clear();

  assert.deepEqual(calls, [
    { command: 'secure_device_id_get_or_create', args: undefined },
    { command: 'rightkit_logs_write', args: { events: ['opened'] } },
    { command: 'rightkit_logs_collect', args: undefined },
    { command: 'rightkit_logs_clear', args: undefined },
    { command: 'rightkit_logs_collect', args: undefined },
    { command: 'rightkit_logs_clear', args: undefined },
  ]);
});
