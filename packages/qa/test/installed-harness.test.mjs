// Tests for the generic installed-app harness: argument parsing, path containment, the isolated
// environment, state snapshots and their comparison, stdin JSON, the process-tree pure helpers, and the
// line-JSON RPC client over a real child process. Run by `pnpm test`.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtempSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { PassThrough } from 'node:stream';
import { test } from 'node:test';
import {
  checkResourceManifest,
  findDeliveryReceipts,
  inside,
  isolatedEnv,
  makeRpcClient,
  parseHarnessArgs,
  readCandidateTools,
  readStdinJson,
  sha256File,
  snapshotTree,
  snapshotsMatch,
  uniqueRoots,
  artifactEvidence,
} from '../src/installed-harness.ts';
import {
  captureBrowserTree,
  captureRootTree,
  descendantsMatching,
  extendTree,
  stopKnownTree,
  stopOwnedTree,
  treeAlive,
} from '../src/process-tree.ts';

const scratch = () => mkdtempSync(path.join(os.tmpdir(), 'harness-test-'));

test('parseHarnessArgs reads flags, both option forms, repeats and ignored options', () => {
  const spec = { booleans: ['--plan'], values: ['--out'], repeatable: ['--case'], ignored: ['--model-path'] };
  const parsed = parseHarnessArgs(['--plan', '--out', '/x', '--case', 'a', '--case=b', '--model-path', '/m'], spec);
  assert.equal(parsed.flags.has('--plan'), true);
  assert.equal(parsed.values.out, '/x');
  assert.deepEqual(parsed.lists.case, ['a', 'b']);
  assert.equal('model-path' in parsed.values, false);
});

test('parseHarnessArgs refuses unknown options and an option without a value', () => {
  const spec = { values: ['--out'] };
  assert.throws(() => parseHarnessArgs(['--bogus', 'x'], spec), /unknown option --bogus/);
  assert.throws(() => parseHarnessArgs(['--out'], spec), /--out needs a value/);
  assert.throws(() => parseHarnessArgs(['--out', '--other'], spec), /--out needs a value/);
  assert.equal(parseHarnessArgs(['--out='], spec).values.out, '');
});

test('inside accepts the root and its children, and refuses siblings and parents', () => {
  const root = path.resolve('/tmp/harness-root');
  assert.equal(inside(root, root), true);
  assert.equal(inside(root, path.join(root, 'a', 'b')), true);
  assert.equal(inside(root, path.resolve('/tmp/harness-root-sibling')), false);
  assert.equal(inside(root, path.resolve('/tmp')), false);
});

test('uniqueRoots resolves, drops empty entries and removes duplicates', () => {
  const roots = uniqueRoots(['/a/b', '/a/b/', '', undefined, null, false, '/c']);
  assert.deepEqual(roots, [path.resolve('/a/b'), path.resolve('/c')]);
});

test('isolatedEnv strips matching keys, sets values, runs the sandbox hook between two set phases', () => {
  const base = { KEEP: '1', APP_OLD: 'x', APP_MODEL_X: 'y', PATH: '/bin' };
  const env = isolatedEnv({
    base,
    strip: /^(APP_|APP_MODEL_)/,
    set: { APP_DATA_DIR: '/work' },
    sandbox: (target) => { target.SEEN_DATA_DIR = target.APP_DATA_DIR; },
    setAfter: { SHARED: '/shared' },
  });
  assert.equal(env.KEEP, '1');
  assert.equal(env.PATH, '/bin');
  assert.equal(env.APP_OLD, undefined);
  assert.equal(env.APP_MODEL_X, undefined);
  assert.equal(env.SEEN_DATA_DIR, '/work');
  assert.equal(env.APP_DATA_DIR, '/work');
  assert.equal(env.SHARED, '/shared');
  assert.equal(base.APP_OLD, 'x', 'the base environment is not modified');
});

test('snapshotTree records files by hash and snapshotsMatch detects a change', async () => {
  const root = scratch();
  try {
    mkdirSync(path.join(root, 'sub'));
    writeFileSync(path.join(root, 'sub', 'a.txt'), 'one');
    const before = await snapshotTree(root);
    const again = await snapshotTree(root);
    assert.equal(snapshotsMatch(before, again), true);
    assert.equal(before.entries['sub/a.txt'].sha256, createHash('sha256').update('one').digest('hex'));
    writeFileSync(path.join(root, 'sub', 'a.txt'), 'two');
    assert.equal(snapshotsMatch(before, await snapshotTree(root)), false);
    assert.deepEqual(await snapshotTree(path.join(root, 'missing')), { exists: false });
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('snapshotTree refuses a tree over its entry bound', async () => {
  const root = scratch();
  try {
    for (const name of ['a', 'b', 'c']) writeFileSync(path.join(root, name), name);
    await assert.rejects(snapshotTree(root, { maxEntries: 2 }), /exceeded entry bound/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('sha256File and artifactEvidence hash files and refuse empty artifacts', async () => {
  const root = scratch();
  try {
    const file = path.join(root, 'f.txt');
    writeFileSync(file, 'hello');
    assert.equal(await sha256File(file), createHash('sha256').update('hello').digest('hex'));
    const evidence = await artifactEvidence(file, 'label');
    assert.equal(evidence.kind, 'file');
    assert.equal(evidence.bytes, 5);
    writeFileSync(path.join(root, 'empty.txt'), '');
    await assert.rejects(artifactEvidence(path.join(root, 'empty.txt'), 'label'), /artifact empty/);
    await assert.rejects(artifactEvidence(path.join(root, 'nope'), 'label'), /artifact missing/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('checkResourceManifest matches size and hash and refuses a changed resource', async () => {
  const root = scratch();
  try {
    writeFileSync(path.join(root, 'tool'), 'abc');
    const sha = createHash('sha256').update('abc').digest('hex');
    const ok = await checkResourceManifest(root, { tool: { bytes: 3, sha256: sha } });
    assert.equal(ok.tool.sha256, sha);
    await assert.rejects(checkResourceManifest(root, { tool: { bytes: 9, sha256: sha } }), /resource size changed/);
    await assert.rejects(checkResourceManifest(root, { tool: { bytes: 3, sha256: '0'.repeat(64) } }), /resource hash changed/);
    await assert.rejects(checkResourceManifest(root, { gone: { bytes: 1, sha256: sha } }), /delivery resource missing/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('findDeliveryReceipts returns matching receipts, newest first, and ignores broken ones', () => {
  const root = scratch();
  try {
    mkdirSync(path.join(root, 'a'));
    mkdirSync(path.join(root, 'b'));
    writeFileSync(path.join(root, 'a', 'delivery.json'), JSON.stringify({ engine_sha256: 'E', app_sha256: 'A', source_revision: 'r1', verified_at: '2026-01-01' }));
    writeFileSync(path.join(root, 'b', 'delivery.json'), JSON.stringify({ engine_sha256: 'E', app_sha256: 'A', source_revision: 'r2', verified_at: '2026-02-01' }));
    writeFileSync(path.join(root, 'b', 'other.json'), '{}');
    writeFileSync(path.join(root, 'a', 'delivery.json.bad'), 'not json');
    const found = findDeliveryReceipts({ root, engineSha256: 'E', appSha256: 'A' });
    assert.deepEqual(found.map((f) => f.source_revision), ['r2', 'r1']);
    assert.deepEqual(findDeliveryReceipts({ root, engineSha256: 'X', appSha256: 'A' }), []);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('readCandidateTools maps upstream names and refuses unknown entries', async () => {
  const root = scratch();
  try {
    writeFileSync(path.join(root, 'yt-dlp_macos'), 'tool');
    const table = { 'yt-dlp_macos': 'yt-dlp', deno: 'deno' };
    const [tool] = await readCandidateTools(root, table);
    assert.equal(tool.as, 'yt-dlp');
    assert.equal(tool.bytes, 4);
    writeFileSync(path.join(root, 'surprise'), 'x');
    await assert.rejects(readCandidateTools(root, table), /unrecognised entries: surprise/);
    await assert.rejects(readCandidateTools(root, undefined), /unsupported on this platform/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test('readStdinJson parses an object, treats empty input as defaults and refuses non-objects', async () => {
  const object = new PassThrough();
  object.end('{"youtube":{"url":"https://example.org/x"}}');
  const parsed = await readStdinJson(object, 1000);
  assert.equal(parsed.source, 'stdin');
  assert.equal(parsed.value.youtube.url, 'https://example.org/x');

  const empty = new PassThrough();
  empty.end('');
  assert.deepEqual(await readStdinJson(empty, 1000), { source: 'defaults:stdin-empty', value: null });

  const array = new PassThrough();
  array.end('[1]');
  await assert.rejects(readStdinJson(array, 1000), /stdin JSON must be an object/);
});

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

test('captureBrowserTree anchors on named directories or markers and takes their children', () => {
  const rows = [
    { pid: 30, parentPid: 1, pgid: 30, creationDate: '', command: '/Applications/Chrome --user-data-dir=/run/browser-profile' },
    { pid: 31, parentPid: 30, pgid: 30, creationDate: '', command: 'chrome-helper' },
    { pid: 32, parentPid: 1, pgid: 32, creationDate: '', command: 'chrome --app-browser' },
    { pid: 33, parentPid: 1, pgid: 33, creationDate: '', command: 'unrelated tool' },
  ];
  const known = new Map();
  captureBrowserTree(known, rows, { dirs: ['/run/browser-profile'], markers: ['app-browser'] });
  assert.deepEqual([...known.keys()].sort((a, b) => a - b), [30, 31, 32]);
  assert.equal(treeAlive(known, rows), true);
  assert.equal(treeAlive(known, rows.filter((row) => row.pid === 33)), false);
});

test('captureBrowserTree leaves out a child whose command line cannot be read', () => {
  const rows = [
    { pid: 40, parentPid: 1, pgid: 40, creationDate: 'a', command: 'chrome --user-data-dir=/run/profile' },
    { pid: 41, parentPid: 40, pgid: 41, creationDate: 'b', command: '' },
    { pid: 42, parentPid: 40, pgid: 42, creationDate: 'c', command: 'chrome --type=renderer' },
  ];
  const known = new Map();
  captureBrowserTree(known, rows, { dirs: ['/run/profile'], markers: [] });
  assert.deepEqual([...known.keys()].sort(), [40, 42]);
});

test('stopOwnedTree fails when the process list cannot be read, after it has stopped the child', { skip: process.platform === 'win32' }, async () => {
  const child = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { detached: true, stdio: 'ignore' });
  const searchPath = process.env.PATH;
  process.env.PATH = '';
  try {
    await assert.rejects(stopOwnedTree({ child }, { reason: 'test', browserDirs: ['/no/such/profile'], browserMarkers: [] }), /ENOENT/);
  } finally {
    process.env.PATH = searchPath;
  }
  assert.ok(child.exitCode !== null || child.signalCode !== null);
});

test('descendantsMatching finds only descendants whose command matches, with their PID', () => {
  const rows = [
    { pid: 40, parentPid: 1, pgid: 40, creationDate: '', command: 'engine' },
    { pid: 41, parentPid: 40, pgid: 40, creationDate: '', command: '/x/Stage.app/Contents/Resources/runtime/yt-dlp --version' },
    { pid: 42, parentPid: 41, pgid: 40, creationDate: '', command: '/x/deno run' },
    { pid: 43, parentPid: 1, pgid: 43, creationDate: '', command: '/other/yt-dlp' },
  ];
  const found = descendantsMatching(40, rows, (row) => {
    const m = row.command.match(/^(\/\S*\/(yt-dlp|deno))(?:\s|$)/);
    return m ? { tool: m[2], path: m[1] } : null;
  });
  assert.deepEqual(found.map((f) => [f.pid, f.tool]), [[41, 'yt-dlp'], [42, 'deno']]);
});

test('stopKnownTree reports gone when nothing was captured, and never signals an unknown table', async () => {
  // An empty capture signals nothing, so this test cannot touch a real process.
  assert.equal(await stopKnownTree(new Map(), () => []), true);
});

test('makeRpcClient exchanges line-JSON frames with a real child process', async () => {
  const script = [
    "const rl = require('node:readline').createInterface({ input: process.stdin });",
    "const out = (f) => process.stdout.write(JSON.stringify(f) + '\\n');",
    "out({ kind: 'hello' });",
    "rl.on('line', (line) => {",
    "  const frame = JSON.parse(line);",
    "  if (frame.method.method === 'fail') return out({ kind: 'response', id: frame.id, outcome: 'err', error: { code: 'E_TEST', message: 'refused' } });",
    "  if (frame.method.method === 'event') out({ kind: 'event', event: 'job_update', id: 7 });",
    "  out({ kind: 'response', id: frame.id, outcome: 'ok', result: { echo: frame.method.method } });",
    "});",
  ].join('\n');
  const child = spawn(process.execPath, ['-e', script], { stdio: ['pipe', 'pipe', 'pipe'] });
  try {
    const rpc = makeRpcClient(child, 5000);
    await rpc.waitFor((frame) => frame.kind === 'hello', 'hello');
    assert.deepEqual(await rpc.send(1, { method: 'health' }), { echo: 'health' });
    await assert.rejects(rpc.send(2, { method: 'fail' }), /E_TEST: refused/);
    assert.deepEqual(await rpc.send(3, { method: 'event' }), { echo: 'event' });
    assert.equal(rpc.events.length, 1);
    assert.equal(rpc.events[0].event, 'job_update');
  } finally {
    child.kill();
  }
});
