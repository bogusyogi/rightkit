import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createInvoke } from '../dist/invoke.js';

test('outside the shell the command is refused with the words given', async () => {
  await assert.rejects(createInvoke()('a_command'), /"a_command" needs the Tauri shell/);
  await assert.rejects(createInvoke({ unavailable: (c) => `no shell for ${c}` })('a_command'), /no shell for a_command/);
});

test('inside the shell the command and its arguments are forwarded', async () => {
  const calls = [];
  globalThis.__TAURI_INTERNALS__ = { invoke: async (command, args) => { calls.push([command, args]); return 7; } };
  try {
    assert.equal(await createInvoke()('a_command', { a: 1 }), 7);
    assert.deepEqual(calls, [['a_command', { a: 1 }]]);
  } finally {
    delete globalThis.__TAURI_INTERNALS__;
  }
});
