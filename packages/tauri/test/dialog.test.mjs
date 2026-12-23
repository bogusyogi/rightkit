import { test } from 'node:test';
import assert from 'node:assert/strict';
import { pickFileWith, pickFilesWith, pickFolderWith } from '../dist/dialog-core.js';

// The plugin's open() is a recorded port passed in as an argument; the wrappers are the code under test.
function recorder(result) {
  const calls = [];
  const open = async (options) => {
    calls.push(options);
    return result;
  };
  return { open, calls };
}

test('pickFolder asks the plugin for one directory and passes every other option through', async () => {
  const { open, calls } = recorder('/work/project');
  const filters = [{ name: 'Media', extensions: ['mp4'] }];
  assert.equal(
    await pickFolderWith(open, { title: 'Open', defaultPath: '/work', canCreateDirectories: false, futurePluginOption: 7, filters }),
    '/work/project',
  );
  assert.deepEqual(calls, [
    { title: 'Open', defaultPath: '/work', canCreateDirectories: false, futurePluginOption: 7, filters, directory: true, multiple: false },
  ]);
});

test('options cannot turn a folder pick into a multi-file pick', async () => {
  const { open, calls } = recorder(null);
  await pickFolderWith(open, { directory: false, multiple: true });
  await pickFileWith(open, { directory: true, multiple: true });
  await pickFilesWith(open, { directory: true, multiple: false });
  assert.deepEqual(calls, [
    { directory: true, multiple: false },
    { directory: false, multiple: false },
    { directory: false, multiple: true },
  ]);
});

test('cancel resolves null for all three, never an empty value or an error', async () => {
  const { open } = recorder(null);
  assert.equal(await pickFolderWith(open), null);
  assert.equal(await pickFileWith(open), null);
  assert.equal(await pickFilesWith(open), null);
});

test('pickFile returns the single path; pickFiles returns the list, and a lone string becomes a one-item list', async () => {
  assert.equal(await pickFileWith(recorder('/a/b.mp4').open, { title: 'File' }), '/a/b.mp4');
  assert.deepEqual(await pickFilesWith(recorder(['/a/1.png', '/a/2.png']).open), ['/a/1.png', '/a/2.png']);
  assert.deepEqual(await pickFilesWith(recorder('/a/1.png').open), ['/a/1.png']);
});

test('refuses a plugin result of the wrong shape instead of guessing', async () => {
  await assert.rejects(pickFolderWith(recorder(['/a']).open), /pickFolder.*an array/);
  await assert.rejects(pickFileWith(recorder(undefined).open), /pickFile.*undefined/);
  await assert.rejects(pickFilesWith(recorder([1, 2]).open), /pickFiles.*an array/);
  await assert.rejects(pickFilesWith(recorder(42).open), /pickFiles.*number/);
});

test('a plugin failure propagates unchanged', async () => {
  const open = async () => {
    throw new Error('plugin down');
  };
  await assert.rejects(pickFolderWith(open), { message: 'plugin down' });
});
