import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createConcealedClipboard, createShell, shellPickers, tauriConcealedClipboard } from '../dist/index.js';

const transport = (answer) => {
  const calls = [];
  return {
    calls,
    invoke: async (command, args) => { calls.push([command, args]); return answer; },
    listen: async () => () => {},
  };
};

test('a concealed copy and its clear call the host commands', async () => {
  const host = transport(true);
  const clipboard = createConcealedClipboard(host);
  await clipboard.copy('value');
  assert.equal(await clipboard.clear(), true);
  assert.deepEqual(host.calls, [['clipboard_copy_secret', { value: 'value' }], ['clipboard_clear_secret', undefined]]);
});

test('the clipboard commands can be named by the caller', async () => {
  const host = transport(false);
  const clipboard = createConcealedClipboard(host, { copy: 'a_copy', clear: 'a_clear' });
  await clipboard.copy('value');
  assert.equal(await clipboard.clear(), false);
  assert.deepEqual(host.calls.map(([command]) => command), ['a_copy', 'a_clear']);
});

test('outside the shell there is no concealed clipboard', () => {
  assert.equal(tauriConcealedClipboard(), undefined);
});

test('a cancelled save picker resolves to undefined', async () => {
  const host = transport(null);
  const pickers = shellPickers(createShell(host));
  assert.equal(await pickers.pickSave({ title: 'Save', defaultPath: 'a.txt' }), undefined);
  assert.deepEqual(host.calls, [['plugin:dialog|save', { options: { title: 'Save', defaultPath: 'a.txt', filters: undefined } }]]);
});

test('with no shell every picker rejects and says so', async () => {
  const pickers = shellPickers(undefined);
  await assert.rejects(pickers.pickFile(), /needs the Tauri shell/);
  await assert.rejects(pickers.pickFolder(), /needs the Tauri shell/);
  await assert.rejects(pickers.pickSave(), /needs the Tauri shell/);
  await assert.rejects(shellPickers(undefined, 'no picker here').pickSave(), /no picker here/);
});
