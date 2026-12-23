// A stop must never signal a stranger's process: the two cases where a PID now names another process.
// Run by `pnpm test`.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { captureRootTree, extendTree } from '../src/process-tree.ts';

test('extendTree walks descendants and skips a reused PID with a different creation date', () => {
  const rows = [
    { pid: 10, parentPid: 1, pgid: 10, creationDate: 'A', command: 'engine' },
    { pid: 11, parentPid: 10, pgid: 10, creationDate: 'A', command: 'child' },
    { pid: 12, parentPid: 11, pgid: 10, creationDate: 'A', command: 'grandchild' },
    { pid: 13, parentPid: 10, pgid: 10, creationDate: 'NEW', command: 'reused' },
  ];
  const known = new Map([[13, { pid: 13, parentPid: 10, pgid: 10, creationDate: 'OLD', command: 'reused' }]]);
  extendTree(rows, [10], known);
  assert.deepEqual([...known.keys()].sort((a, b) => a - b), [11, 12, 13]);
  assert.equal(known.get(13).creationDate, 'OLD');
});

test('captureRootTree refuses a root PID that now names another process', () => {
  const rows = [{ pid: 20, parentPid: 1, pgid: 20, creationDate: 'NEW', command: 'other' }];
  const known = new Map([[20, { pid: 20, parentPid: 1, pgid: 20, creationDate: 'OLD', command: 'engine' }]]);
  assert.throws(() => captureRootTree(rows, 20, known), /Windows engine PID was reused/);
});
