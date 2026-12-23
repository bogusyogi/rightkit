import './test-support/broker-guard.mjs';
import { tempRoot } from './test-support/temp-roots.mjs';
import { needsRealHost } from './test-support/real-host.mjs';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import { EventEmitter } from 'node:events';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { pathToFileURL } from 'node:url';
import { execFileSync } from './background-process.mjs';
import { checkPublicationGate, provenGateSteps, publishGatedTarball } from './publication-gate.mjs';
import { startRun, endRun } from './gate-stages.mjs';
import { mintTestCapability } from './test-support/publish-capability-fixture.mjs';
import { LOCAL_WIN32_HOST_POLICY_REASON, LocalPublishError, batchCargoExecute, batchClippyInvocations, checkCrateLayers, npmBuildClosureArgs, consumerRows, deriveCrateLayers, hostScratchRoot, localTestPlan, parseCrateLayers, parseLocalPublishArgs, runLocalPublishUploadEngine as runLocalPublish, compileLocalUnit, packageLocalUnit, qualifyLocalUnit, closeLocalUnit, localUnitCompileRequests } from './local-publish.mjs';
import { runCargoAsync, spawnCollect } from './managed-cargo.mjs';
import { tgzOf } from '../../scripts/ci/test-support/tgz.mjs';
import { npmContentDigest } from './pack-digest.mjs';
import { hostTarget } from './cross-targets.mjs';
const DEMO_TGZ = tgzOf([{ path: 'package/package.json', data: '{"name":"@rightkit/demo"}' }, { path: 'package/index.mjs', data: 'export {};\n' }]);
const RELEASE_ENTRIES = [{ path: 'package/package.json', data: '{}' }, { path: 'package/bin/darwin/rightkit-swap', data: 'signed-helper', mode: 0o755 }, { path: 'package/bin/darwin/rightkit-swap.sign.json', data: '{"schema":1}' }];
const RELEASE_TGZ = tgzOf(RELEASE_ENTRIES);

const HEAD = 'a'.repeat(40);
// Every compiling Cargo call builds the one release output for this host (GC-A07/A15).
const ONE = (platform = 'darwin') => `--profile release --target ${hostTarget(platform, process.arch)}`;
const LIBTEST = 'test result: ok. 12 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n';
const TOKEN = 'npm_' + 'FAKEFAKEFAKEFAKEFAKEFAKEFAKEFAKEFAKE';
const results = await import(pathToFileURL(path.resolve(import.meta.dirname, '../../scripts/ci/test-results.mjs')).href);

function workspace({ kind = 'npm', assetGated = false, gateConfig = {} } = {}) {
  const root = tempRoot('rk-local-publish-test-');
  const dir = kind === 'npm' ? 'packages/demo' : 'crates/rightkit-demo';
  fs.mkdirSync(path.join(root, dir), { recursive: true });
  fs.mkdirSync(path.join(root, 'ci'), { recursive: true });
  fs.writeFileSync(path.join(root, 'ci', 'gate.config.json'), JSON.stringify(gateConfig));
  fs.writeFileSync(path.join(root, 'ci', 'asset-gated.json'), JSON.stringify(assetGated ? { npm: { '@rightkit/demo': 'x' }, crates: { 'rightkit-demo': 'x' } } : {}));
  if (kind === 'npm') fs.writeFileSync(path.join(root, dir, 'package.json'), JSON.stringify({ name: '@rightkit/demo', version: '1.2.3', scripts: { test: 'node --test' } }));
  return root;
}

function harness(root, kind, over = {}) {
  const calls = []; const logs = []; const envs = [];
  const unit = kind === 'npm' ? '@rightkit/demo' : 'rightkit-demo';
  const argv = kind === 'npm' ? ['--package', unit, '--local', '--workspace', root] : ['--crate', unit, '--local', '--workspace', root];
  const published = [];
  const deps = {
    requireDoor: () => ({}),
    log: (line) => logs.push(line),
    platform: 'darwin',
    arch: 'arm64',
    now: () => '2026-10-14T00:00:00.000Z',
    localBuildGranted: () => true,
    tmpdir: tempRoot('rk-local-publish-scratch-'),
    git: (args) => (args[0] === 'rev-parse' ? HEAD : ''),
    registryHas: async () => false,
    readCargoPackage: () => ({ name: 'rightkit-demo', version: '1.2.3' }),
    loadWorkspaceModules: async () => ({ results, checkNpmTarball: () => ({ problems: [] }) }),
    run: (command, args, options) => {
      calls.push({ command, args, env: options.env });
      envs.push(options.env);
      const text = `${command} ${args.join(' ')}`;
      if (args.includes('--pack-destination')) fs.writeFileSync(path.join(args[args.indexOf('--pack-destination') + 1], 'rightkit-demo-1.2.3.tgz'), DEMO_TGZ);
      if (command === 'cargo' && args[0] === 'metadata') {
        fs.mkdirSync(path.join(root, 'target', 'package'), { recursive: true });
        fs.writeFileSync(path.join(root, 'target', 'package', 'rightkit-demo-1.2.3.crate'), 'crate-bytes');
        return { status: 0, stdout: JSON.stringify({ target_directory: path.join(root, 'target') }), stderr: '' };
      }
      return { status: 0, stdout: /\btest\b/.test(text) ? LIBTEST : '', stderr: '' };
    },
    enforceGate: (options) => {
      const gate = checkPublicationGate({ ...options, git: (args) => (args[0] === 'rev-parse' ? HEAD : '') });
      assert.deepEqual(gate.missing, []);
      return gate;
    },
    publishGatedTarball: (info) => published.push({ ...info, bytes: fs.readFileSync(info.tarball) }),
    runCargoPublish: async (options) => { published.push(options); return { name: 'rightkit-demo', version: '1.2.3' }; },
    recordPublished: (entry) => published.push({ recorded: entry }),
    ...over,
  };
  return { run: () => runLocalPublish(kind, argv, deps), calls, logs, published, deps, envs, root };
}

const refused = (promise, pattern) => assert.rejects(promise, (error) => error instanceof LocalPublishError && pattern.test(error.message));

test('data: an npm pack goes to the disk policy\'s scratch root where the host has it, and to the system temp directory where it does not (a hosted runner has no /Volumes/D or D:\\)', () => {
  const seen = [];
  const has = (...roots) => (p) => { seen.push(p); return roots.includes(p); };
  assert.equal(hostScratchRoot('darwin', has('/Volumes/D/scratch')), '/Volumes/D/scratch');
  assert.equal(hostScratchRoot('linux', has('/Volumes/D/scratch')), '/Volumes/D/scratch');
  assert.equal(hostScratchRoot('win32', has('D:\\scratch')), 'D:\\scratch');
  assert.equal(hostScratchRoot('darwin', has()), os.tmpdir(), 'no policy root on this host: the system temp directory');
  assert.equal(hostScratchRoot('win32', has('/Volumes/D/scratch')), os.tmpdir(), 'the Windows root is D:\\scratch, not the Mac one');
  assert.deepEqual(seen, ['/Volumes/D/scratch', '/Volumes/D/scratch', 'D:\\scratch', '/Volumes/D/scratch', 'D:\\scratch']);
});

test('argument parsing demands --local and a well-formed unit', () => {
  assert.throws(() => parseLocalPublishArgs('npm', ['--package', '@rightkit/x']), /--local is required/);
  assert.throws(() => parseLocalPublishArgs('npm', ['--local']), /requires --package/);
  assert.throws(() => parseLocalPublishArgs('cargo', ['--local', '--crate', 'Bad_Name']), /requires --crate/);
  assert.throws(() => parseLocalPublishArgs('npm', ['--local', '--package', '@rightkit/x', '--skip-tests']), /unknown publish npm --local option/);
  assert.throws(() => parseLocalPublishArgs('npm', ['--local', '--package', '@rightkit/x', '--evidence', 'e.json']), /unknown publish npm --local option/);
});

test('refuses without the local-build grant, off the Mac, on a dirty tree and for a published version', async () => {
  const root = workspace();
  await refused(harness(root, 'npm', { localBuildGranted: () => false }).run(), /local-build grant/);
  await refused(harness(root, 'npm', { platform: 'linux' }).run(), /uploads only through publish-local npm; on linux it qualifies/);
  await refused(harness(root, 'npm', { git: (args) => (args[0] === 'rev-parse' ? HEAD : ' M packages/demo/index.js') }).run(), /not clean/);
  await refused(harness(root, 'npm', { git: () => null }).run(), /cannot resolve HEAD/);
  await refused(harness(root, 'npm', { registryHas: async () => true }).run(), /already on the npm registry/);
  await assert.rejects(harness(root, 'npm', { registryHas: async () => { throw new Error('registry unreachable'); } }).run(), /registry unreachable/);
  assert.equal(fs.existsSync(path.join(root, 'release-evidence')), false);
});

test('refuses when a unit test command fails, and publishes nothing', async () => {
  const root = workspace({ kind: 'cargo' });
  const h = harness(root, 'cargo', { run: (command, args) => (args[0] === 'test' ? { status: 101, stdout: 'test result: FAILED. 1 passed; 1 failed; 0 ignored', stderr: 'boom' } : { status: 0, stdout: '', stderr: '' }) });
  await refused(h.run(), /step failed.*cargo test -p rightkit-demo/s);
  assert.deepEqual(h.published, []);
  assert.equal(fs.existsSync(path.join(root, 'release-evidence')), false);
});

test('failed gate output preserves stdout test names before long stderr', async () => {
  const root = workspace({ kind: 'cargo' });
  const marker = 'test peer::tests::cross_user_socket_is_rejected ... FAILED';
  const stderr = Array.from({ length: 50 }, (_, i) => `stderr line ${i}`).join('\n');
  const h = harness(root, 'cargo', { run: (command, args) => (args[0] === 'test'
    ? { status: 101, stdout: `${marker}\ntest result: FAILED. 1 passed; 1 failed; 0 ignored`, stderr }
    : { status: 0, stdout: '', stderr: '' }) });
  await assert.rejects(h.run(), (error) => error instanceof LocalPublishError
    && error.message.includes(`stdout:\n${marker}`)
    && error.message.includes('stderr:\nstderr line 0')
    && error.message.includes('stderr line 49'));
  assert.deepEqual(h.published, []);
  assert.equal(fs.existsSync(path.join(root, 'release-evidence')), false);
});

test('refuses a skip outside an asset-gated unit', async () => {
  const root = workspace();
  const skipping = harness(root, 'npm', { run: (command, args) => ({ status: 0, stdout: args.includes('test') ? `${LIBTEST}SKIP needs chrome\n` : '', stderr: '' }) });
  await refused(skipping.run(), /skipped/);
  assert.deepEqual(skipping.published, []);
  assert.equal(fs.existsSync(path.join(root, 'release-evidence')), false);
});

test('the test plan mirrors scripts/ci/gate.mjs (feature sets, serial run, clippy on every set)', () => {
  const config = { rust: { 'rightkit-demo': { featureSets: [['--all-features'], ['--features', 'async']], alsoSerial: true } } };
  const plan = localTestPlan({ kind: 'cargo', unit: 'rightkit-demo', dir: 'crates/rightkit-demo', config });
  assert.deepEqual(plan.steps.map((s) => s.args.join(' ')), [
    'test -p rightkit-demo --message-format=json-render-diagnostics --all-features --no-fail-fast -- --show-output',
    'test -p rightkit-demo --message-format=json-render-diagnostics --all-features --no-fail-fast -- --test-threads=1 --show-output',
    'test -p rightkit-demo --message-format=json-render-diagnostics --features async --no-fail-fast -- --show-output',
    'test -p rightkit-demo --message-format=json-render-diagnostics --features async --no-fail-fast -- --test-threads=1 --show-output',
    'clippy -p rightkit-demo --message-format=json-render-diagnostics --no-deps --all-targets --all-features -- -D warnings',
    'clippy -p rightkit-demo --message-format=json-render-diagnostics --no-deps --all-targets --features async -- -D warnings',
    'doc -p rightkit-demo --message-format=json-render-diagnostics --no-deps --all-features',
    'doc -p rightkit-demo --message-format=json-render-diagnostics --no-deps --features async',
  ]);
  assert.ok(plan.steps.filter((s) => s.args[0] === 'doc').every((s) => s.env?.RUSTDOCFLAGS === '-D warnings' && s.test === false), 'rustdoc runs with -D warnings, as the CI shards and native verify do');
  assert.deepEqual(plan.featureLabels, ['--all-features', '--features async']);
  assert.throws(() => localTestPlan({ kind: 'cargo', unit: 'rightkit-demo', dir: 'x', config: { rust: { 'rightkit-demo': { os: ['windows'] } } } }), /restricted to windows/);
  // End-to-end tests only (8811af2d2): a package without a test script plans its build alone.
  assert.deepEqual(localTestPlan({ kind: 'npm', unit: '@rightkit/demo', dir: 'packages/demo', manifest: { scripts: {} } }).steps, [{ command: 'pnpm', args: npmBuildClosureArgs('@rightkit/demo'), test: false }]);
});

test('the plan compiles every feature: --all-features by default, explicit sets for exclusive features, none when already tested', () => {
  const plan = (entry) => localTestPlan({ kind: 'cargo', unit: 'rightkit-demo', dir: 'crates/rightkit-demo', config: { rust: { 'rightkit-demo': entry } } }).steps.map((s) => s.args.join(' ')).filter((a) => a.startsWith('check'));
  assert.deepEqual(plan({}), ['check -p rightkit-demo --message-format=json-render-diagnostics --all-targets --all-features']);
  assert.deepEqual(plan({ checkFeatureSets: [['--features', 'a'], ['--features', 'b']] }), ['check -p rightkit-demo --message-format=json-render-diagnostics --all-targets --features a', 'check -p rightkit-demo --message-format=json-render-diagnostics --all-targets --features b']);
  assert.deepEqual(plan({ featureSets: [['--all-features']] }), []);
});

const WV2_ROW = { manifestPath: 'ci/consumers/wv2-0_39/Cargo.toml', args: ['--no-default-features', '--features', 'wv2-0_39'], kind: 'check', targets: ['x86_64-pc-windows-msvc'], locked: true };
const consumerPlan = (entry, extra = {}) => localTestPlan({ kind: 'cargo', unit: 'rightkit-demo', dir: 'crates/rightkit-demo', config: { rust: { 'rightkit-demo': entry } }, ...extra });

test('consumerRows: a valid row is normalised, defaults apply, and a crate without rows has none', () => {
  assert.deepEqual(consumerRows('rightkit-demo', {}), []);
  assert.deepEqual(consumerRows('rightkit-demo', { consumerRows: [WV2_ROW] }), [WV2_ROW]);
  assert.deepEqual(consumerRows('rightkit-demo', { consumerRows: [{ manifestPath: 'ci/consumers/a/b/Cargo.toml' }] }), [{ manifestPath: 'ci/consumers/a/b/Cargo.toml', kind: 'check', args: [], targets: [], locked: true }]);
});

test('consumerRows: refuses unknown fields and malformed values', () => {
  const bad = (row, pattern) => assert.throws(() => consumerRows('rightkit-demo', { consumerRows: [row] }), (error) => error instanceof LocalPublishError && pattern.test(error.message));
  bad({ ...WV2_ROW, extra: 1 }, /unknown field "extra"/);
  bad({ ...WV2_ROW, os: ['windows'] }, /unknown field "os"/);
  bad({ args: [] }, /manifestPath/);
  for (const manifestPath of ['Cargo.toml', '/abs/ci/consumers/x/Cargo.toml', 'ci/consumers/../../Cargo.toml', 'ci/consumers/x/../y/Cargo.toml', 'ci/consumers/./x/Cargo.toml', 'ci\\consumers\\x\\Cargo.toml', 'crates/x/Cargo.toml', 'ci/consumers/x/Cargo.lock', 'ci/consumers/Cargo.toml']) bad({ ...WV2_ROW, manifestPath }, /manifestPath/);
  bad({ ...WV2_ROW, kind: 'test' }, /kind must be/);
  bad({ ...WV2_ROW, kind: 'clippy' }, /kind must be/);
  bad({ ...WV2_ROW, locked: false }, /locked must be true/);
  bad({ ...WV2_ROW, locked: 'yes' }, /locked must be true/);
  bad({ ...WV2_ROW, args: '--features x' }, /args must be an array/);
  bad({ ...WV2_ROW, args: ['--features', 3] }, /args must be an array/);
  for (const arg of ['--manifest-path', '--manifest-path=x', '--target=x86_64-pc-windows-msvc', '--locked', '--offline', '-p', '-pfoo', '--package', '--workspace', '--message-format=json', '--jobs=2', '-j2', '-Zunstable-options', '--release', '--']) bad({ ...WV2_ROW, args: [arg] }, /args may not contain/);
  // 0.4.1 review A1: an ALLOWLIST. A "passing" no-op (-h/--help/--version) and every other Cargo option are refused.
  for (const arg of ['-h', '--help', '-V', '--version', '--target-dir', '--target-dir=out', '-C', '-Cfoo', '--directory=x', '--color', '--color=never', '--timings', '--ignore-rust-version', '-q', '-v', '--bin', '--features=--help', '--features=', '--unknown', 'extra']) bad({ ...WV2_ROW, args: [arg] }, /args may not contain/);
  bad({ ...WV2_ROW, args: ['--features'] }, /--features needs a feature list/);
  bad({ ...WV2_ROW, args: ['--features', '--help'] }, /--features needs a feature list/);
  bad({ ...WV2_ROW, args: ['-F', '-h'] }, /-F needs a feature list/);
  bad({ ...WV2_ROW, args: ['--features', 'a b'] }, /--features needs a feature list/);
  bad({ ...WV2_ROW, args: ['--features', 'a', 'b'] }, /args may not contain "b"/);
  bad({ ...WV2_ROW, args: ['--all-features', '-h'] }, /args may not contain "-h"/);
  bad({ ...WV2_ROW, targets: 'x86_64-pc-windows-msvc' }, /targets must be an array/);
  bad({ ...WV2_ROW, targets: ['not a triple'] }, /target triples/);
  bad({ ...WV2_ROW, targets: ['x86_64-pc-windows-msvc', 'x86_64-pc-windows-msvc'] }, /twice/);
  assert.throws(() => consumerRows('rightkit-demo', { consumerRows: [WV2_ROW, WV2_ROW] }), /repeats an earlier row/);
  assert.throws(() => consumerRows('rightkit-demo', { consumerRows: 'x' }), /consumerRows must be an array/);
  assert.throws(() => consumerRows('rightkit-demo', { consumerRows: [null] }), /must be an object/);
  assert.throws(() => consumerRows('rightkit-demo', { consumerRows: [[]] }), /must be an object/);
});

test('consumerRows: the allowlisted args are accepted unchanged and in order', () => {
  const ok = (args) => assert.deepEqual(consumerRows('rightkit-demo', { consumerRows: [{ manifestPath: 'ci/consumers/x/Cargo.toml', args }] })[0].args, args);
  ok([]);
  ok(['--features', 'a,b']);
  ok(['--features=a,dep/feat,dep?/x']);
  ok(['-F', 'wv2-0_39']);
  ok(['--no-default-features', '--features', 'wv2-0_39']);
  ok(['--all-features']);
  for (const kind of ['--lib', '--bins', '--tests', '--examples', '--benches', '--all-targets']) ok([kind]);
  ok(['--no-default-features', '--lib', '--tests', '--features=x']);
});

test('consumerRows: the plan runs each row as a locked --manifest-path check after the crate checks, one per target, for the owning crate only', () => {
  const steps = (entry, unit = 'rightkit-demo', extra = {}) => localTestPlan({ kind: 'cargo', unit, dir: `crates/${unit}`, config: { rust: { 'rightkit-demo': entry } }, ...extra }).steps.map((s) => s.args.join(' '));
  const entry = { consumerRows: [WV2_ROW, { manifestPath: 'ci/consumers/second/Cargo.toml', targets: ['x86_64-pc-windows-msvc', 'aarch64-pc-windows-msvc'] }] };
  assert.deepEqual(steps(entry).filter((a) => a.includes('--manifest-path')), [
    'check --manifest-path ci/consumers/wv2-0_39/Cargo.toml --locked --target x86_64-pc-windows-msvc --no-default-features --features wv2-0_39',
    'check --manifest-path ci/consumers/second/Cargo.toml --locked --target x86_64-pc-windows-msvc',
    'check --manifest-path ci/consumers/second/Cargo.toml --locked --target aarch64-pc-windows-msvc',
  ]);
  assert.match(steps(entry).at(-3), /^check --manifest-path ci\/consumers\/wv2-0_39/);
  assert.deepEqual(steps({ consumerRows: [{ manifestPath: 'ci/consumers/x/Cargo.toml' }] }).at(-1), 'check --manifest-path ci/consumers/x/Cargo.toml --locked');
  // Another crate reads its own entry: it gets no row from this one, and its plan carries none.
  assert.deepEqual(steps(entry, 'rightkit-other').filter((a) => a.includes('--manifest-path')), []);
  assert.deepEqual(consumerPlan({}).consumerRows, []);
  assert.deepEqual(consumerPlan({ consumerRows: [WV2_ROW] }).consumerRows, [WV2_ROW]);
  // The rows are not tests, so no test result is demanded of them.
  assert.ok(consumerPlan({ consumerRows: [WV2_ROW] }).steps.every((s) => s.test === (s.args[0] === 'test')));
  // Batch mode lints in the batch but still runs the consumer rows per crate.
  assert.equal(consumerPlan({ consumerRows: [WV2_ROW] }, { batch: true }).steps.filter((s) => s.args.includes('--manifest-path')).length, 1);
  // A malformed row stops the plan, so a batch refuses before anything runs.
  assert.throws(() => consumerPlan({ consumerRows: [{ ...WV2_ROW, extra: true }] }), /unknown field/);
});

test('consumerRows: a cargo publish runs the row with the same evidence recording, and refuses a missing manifest, lock or dirty consumer directory', async () => {
  const gateConfig = { rust: { 'rightkit-demo': { consumerRows: [WV2_ROW] } } };
  const expected = 'cargo check --manifest-path ci/consumers/wv2-0_39/Cargo.toml --locked --target x86_64-pc-windows-msvc --no-default-features --features wv2-0_39';
  const withConsumer = (lock = true) => {
    const root = workspace({ kind: 'cargo', gateConfig });
    fs.mkdirSync(path.join(root, 'ci', 'consumers', 'wv2-0_39'), { recursive: true });
    fs.writeFileSync(path.join(root, 'ci', 'consumers', 'wv2-0_39', 'Cargo.toml'), '[package]\n');
    if (lock) fs.writeFileSync(path.join(root, 'ci', 'consumers', 'wv2-0_39', 'Cargo.lock'), '');
    return root;
  };
  const root = withConsumer();
  const h = harness(root, 'cargo');
  const result = await h.run();
  const call = h.calls.find((c) => c.args.includes('--manifest-path'));
  assert.deepEqual([call.command, call.args.join(' ')], ['cargo', expected.slice('cargo '.length).replace('check ', 'check --profile release ')]);
  const evidence = JSON.parse(fs.readFileSync(result.evidencePath, 'utf8'));
  assert.ok(evidence.runs[0].steps.some((step) => step.command === expected && step.ok === true && step.executed === undefined));
  assert.match(evidence.runs[0].command, /cargo check --manifest-path ci\/consumers\/wv2-0_39\/Cargo\.toml --locked --target x86_64-pc-windows-msvc/);
  // A failing row refuses the publish and writes no evidence.
  const failing = harness(withConsumer(), 'cargo', { run: (command, args) => (args.includes('--manifest-path') ? { status: 101, stdout: '', stderr: 'error[E0599]' } : { status: 0, stdout: /\btest\b/.test(args.join(' ')) ? LIBTEST : '', stderr: '' }) });
  await refused(failing.run(), /step failed.*--manifest-path ci\/consumers\/wv2-0_39\/Cargo\.toml/s);
  assert.deepEqual(failing.published, []);
  assert.equal(fs.existsSync(path.join(failing.root, 'release-evidence')), false);
  // Missing lock, and an uncommitted change in the consumer directory, both refuse before any command runs.
  const noLock = harness(withConsumer(false), 'cargo');
  await refused(noLock.run(), /consumer row needs ci\/consumers\/wv2-0_39\/Cargo\.lock/);
  assert.deepEqual(noLock.calls, []);
  const dirty = harness(withConsumer(), 'cargo', { git: (args) => (args[0] === 'rev-parse' ? HEAD : args.includes('ci/consumers/wv2-0_39') ? ' M ci/consumers/wv2-0_39/Cargo.lock' : '') });
  await refused(dirty.run(), /not clean for the consumer rows/);
  assert.deepEqual(dirty.calls, []);
});

test('gate config: an uncommitted ci/gate.config.json or ci/asset-gated.json refuses a single cargo publish before any command (0.4.1 review A3)', async () => {
  for (const file of ['ci/gate.config.json', 'ci/asset-gated.json']) {
    const h = harness(workspace({ kind: 'cargo' }), 'cargo', { git: (args) => (args[0] === 'rev-parse' ? HEAD : args[0] === 'status' && args.includes(file) ? ` M ${file}` : '') });
    await refused(h.run(), /not clean for crates\/rightkit-demo or the gate config/);
    assert.deepEqual(h.calls, []);
    assert.equal(fs.existsSync(path.join(h.root, 'release-evidence')), false);
  }
});

test('consumerRows: the manifest and lock must be tracked by git and resolve inside the workspace at their own path (0.4.1 review A5)', async (t) => {
  const gateConfig = { rust: { 'rightkit-demo': { consumerRows: [{ manifestPath: 'ci/consumers/wv2-0_39/Cargo.toml' }] } } };
  const withConsumer = () => {
    const root = workspace({ kind: 'cargo', gateConfig });
    fs.mkdirSync(path.join(root, 'ci', 'consumers', 'wv2-0_39'), { recursive: true });
    fs.writeFileSync(path.join(root, 'ci', 'consumers', 'wv2-0_39', 'Cargo.toml'), '[package]\n');
    fs.writeFileSync(path.join(root, 'ci', 'consumers', 'wv2-0_39', 'Cargo.lock'), '');
    return root;
  };
  // An untracked (or ignored) manifest or lock: git ls-files --error-unmatch fails.
  for (const file of ['ci/consumers/wv2-0_39/Cargo.toml', 'ci/consumers/wv2-0_39/Cargo.lock']) {
    const h = harness(withConsumer(), 'cargo', { git: (args) => (args[0] === 'ls-files' && args.includes(file) ? null : args[0] === 'rev-parse' ? HEAD : '') });
    await refused(h.run(), new RegExp(`consumer row file ${file.replace(/[.]/g, '\\.')} is not tracked by git`));
    assert.deepEqual(h.calls, []);
  }
  const ok = harness(withConsumer(), 'cargo');
  await ok.run();
  // A symlink at the lock path aims the check at a file git status of the consumer directory does not describe.
  const root = withConsumer();
  const lock = path.join(root, 'ci', 'consumers', 'wv2-0_39', 'Cargo.lock');
  fs.writeFileSync(path.join(root, 'elsewhere.lock'), '');
  fs.rmSync(lock);
  try { fs.symlinkSync(path.join(root, 'elsewhere.lock'), lock, 'file'); } catch { t.skip('symlinks are not available on this host'); return; }
  const linked = harness(root, 'cargo');
  await refused(linked.run(), /Cargo\.lock resolves outside its own path in the workspace/);
  assert.deepEqual(linked.calls, []);
});

test('npm: writes schema-valid darwin-only evidence the gate accepts and publishes the packed tarball', async () => {
  const root = workspace();
  const h = harness(root, 'npm');
  const result = await h.run();
  // Each pnpm step goes through the one door (build-launch.mjs): a rightkit-pnpm broker job on a managed host, direct elsewhere.
  const { buildLaunch } = await import('./build-launch.mjs');
  const door = (args) => { const t = buildLaunch('pnpm', args, { exists: fs.existsSync }); return `${path.basename(t.command)} ${t.args.join(' ')}`; };
  assert.deepEqual(h.calls.map((c) => `${path.basename(c.command)} ${c.args.join(' ')}`).slice(0, 2), [door(npmBuildClosureArgs('@rightkit/demo')), door(['--dir', 'packages/demo', 'run', 'test'])]);
  assert.equal(h.envs[0].RIGHTKIT_REQUIRE_ASSETS, '1');
  const evidence = JSON.parse(fs.readFileSync(result.evidencePath, 'utf8'));
  assert.equal(result.evidencePath, path.join(root, 'release-evidence', 'gate', 'npm-rightkit-demo.json'));
  const bytes = DEMO_TGZ;
  assert.equal(evidence.artifactSha256, crypto.createHash('sha256').update(bytes).digest('hex'));
  assert.deepEqual([evidence.schema, evidence.kind, evidence.name, evidence.version, evidence.commit], [1, 'npm', '@rightkit/demo', '1.2.3', HEAD]);
  assert.equal(evidence.hostPolicy, 'darwin-only');
  assert.match(evidence.hostPolicyReason, /local-build grant/);
  assert.equal(evidence.runs.length, 1);
  assert.deepEqual([evidence.runs[0].host.os, evidence.runs[0].operator, evidence.runs[0].failed, evidence.runs[0].passed], ['darwin', 'agent (local-build grant)', 0, 12]);
  assert.match(evidence.runs[0].command, /pnpm --dir packages\/demo run test/);
  const gate = checkPublicationGate({ kind: 'npm', name: '@rightkit/demo', version: '1.2.3', packagePath: path.join(root, 'packages/demo'), evidencePath: result.evidencePath, git: (args) => (args[0] === 'rev-parse' ? HEAD : '') });
  assert.deepEqual(gate.missing, []);
  assert.equal(h.published.length, 1);
  assert.deepEqual(h.published[0].bytes, DEMO_TGZ);
  assert.match(h.published[0].tarball, /rightkit-demo-1\.2\.3\.tgz$/);
  assert.equal(h.published[0].evidencePath, result.evidencePath);
});

test('asset-gated unit: RIGHTKIT_REQUIRE_ASSETS=0 and the skipped count is recorded, not hidden', async () => {
  const root = workspace({ assetGated: true });
  const h = harness(root, 'npm', { run: (command, args, options) => { if (args.includes('--pack-destination')) fs.writeFileSync(path.join(args[args.indexOf('--pack-destination') + 1], 'rightkit-demo-1.2.3.tgz'), DEMO_TGZ); return { status: 0, stdout: args.includes('test') ? `${LIBTEST}SKIP needs sibling\n` : '', stderr: '' }; } });
  const result = await h.run();
  const run = JSON.parse(fs.readFileSync(result.evidencePath, 'utf8')).runs[0];
  assert.equal(run.requireAssets, '0');
  assert.equal(run.assetGated, true);
  assert.equal(run.skipped, 1);
});

test('npm: the Keychain token never reaches the output, even when npm echoes it', async () => {
  const root = workspace();
  const written = [];
  const real = process.stdout.write.bind(process.stdout);
  const spawn = (command, args) => {
    if (command === 'npm' && args[0] === 'publish') return { status: 1, stdout: `auth failed for ${TOKEN}`, stderr: '' };
    return { status: 0, stdout: '', stderr: '' };
  };
  const h = harness(root, 'npm', {
    publishGatedTarball: (info) => publishGatedTarball({ ...info, capability: mintTestCapability({ registry: 'npm', archives: [{ name: info.name, version: info.version, sha256: crypto.createHash('sha256').update(fs.readFileSync(info.tarball)).digest('hex') }] }) }, { readToken: () => TOKEN, spawnSync: spawn, recordPublished() {}, sleep() {}, verifyTimeoutMs: 0 }),
  });
  process.stdout.write = (chunk, ...rest) => { written.push(String(chunk)); return real(chunk, ...rest); };
  let message = '';
  try { await h.run(); } catch (error) { message = error.message; } finally { process.stdout.write = real; }
  assert.match(message, /npm publish failed/);
  assert.ok(!message.includes(TOKEN));
  assert.ok(!written.join('').includes(TOKEN));
  assert.ok(!h.logs.join('\n').includes(TOKEN));
});

test('cargo: the same gate and publish flow run on the evidence it wrote', async () => {
  const root = workspace({ kind: 'cargo', gateConfig: { rust: { 'rightkit-demo': { featureSets: [['--all-features']] } } } });
  const h = harness(root, 'cargo');
  const result = await h.run();
  assert.deepEqual(h.calls.map((c) => c.args.join(' ')), [
    `test ${ONE()} -p rightkit-demo --message-format=json-render-diagnostics --all-features --no-fail-fast -- --show-output`,
    `clippy ${ONE()} -p rightkit-demo --message-format=json-render-diagnostics --no-deps --all-targets --all-features -- -D warnings`,
    `doc ${ONE()} -p rightkit-demo --message-format=json-render-diagnostics --no-deps --all-features`,
    'package --locked --no-verify -p rightkit-demo',
    'metadata --offline --format-version 1 --no-deps',
  ]);
  const evidence = JSON.parse(fs.readFileSync(result.evidencePath, 'utf8'));
  assert.equal(evidence.artifactSha256, crypto.createHash('sha256').update('crate-bytes').digest('hex'));
  assert.deepEqual(evidence.runs[0].features, ['--all-features']);
  const call = h.published.find((entry) => entry.crate);
  assert.equal(call.evidence, result.evidencePath);
  assert.equal(call.dryRun, false);
  assert.equal(call.trustEvidenceSteps, true);
  assert.equal(call.verifyOnPublish, true);
  assert.equal(call.offlineReadOnly, true);
  assert.deepEqual(h.published.find((entry) => entry.recorded).recorded, { registry: 'cargo', name: 'rightkit-demo', version: '1.2.3' });
});

const IGNORED = 'test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out\n';

test('an ignored test is refused unless the unit is named, by flag or by a written reason in ci/gate.config.json', async () => {
  const runFor = (root) => (command, args) => {
    if (command === 'cargo' && args[0] === 'metadata') {
      fs.mkdirSync(path.join(root, 'target', 'package'), { recursive: true });
      fs.writeFileSync(path.join(root, 'target', 'package', 'rightkit-demo-1.2.3.crate'), 'c');
      return { status: 0, stdout: JSON.stringify({ target_directory: path.join(root, 'target') }), stderr: '' };
    }
    return { status: 0, stdout: command === 'cargo' && args[0] === 'test' ? IGNORED : '', stderr: '' };
  };
  const plain = workspace({ kind: 'cargo' });
  await refused(harness(plain, 'cargo', { run: runFor(plain) }).run(), /1 ignored test\(s\); an ignored test is not a pass/);
  const reasoned = workspace({ kind: 'cargo', gateConfig: { rust: { 'rightkit-demo': { allowIgnored: 'the re-exec helper is ignored on purpose' } } } });
  const result = await harness(reasoned, 'cargo', { run: runFor(reasoned) }).run();
  const evidenceRun = JSON.parse(fs.readFileSync(result.evidencePath, 'utf8')).runs[0];
  assert.deepEqual([evidenceRun.ignored, evidenceRun.allowIgnored, evidenceRun.allowIgnoredReason], [1, true, 'the re-exec helper is ignored on purpose']);
  // A blank reason is not a reason.
  const blank = workspace({ kind: 'cargo', gateConfig: { rust: { 'rightkit-demo': { allowIgnored: '  ' } } } });
  await refused(harness(blank, 'cargo', { run: runFor(blank) }).run(), /ignored test/);
});

// ---- batch mode ----
const TREE = 'b'.repeat(40);
const LAYER_FILE = '# layer 1\nrightkit-a\nrightkit-b\n\n# layer 2\nrightkit-c\n';

test('crates files and --crates parse; layers are checked or derived from the in-batch dependencies', () => {
  assert.deepEqual(parseCrateLayers(LAYER_FILE), [['rightkit-a', 'rightkit-b'], ['rightkit-c']]);
  assert.deepEqual(parseCrateLayers('\n\nrightkit-a\n\n\n\nrightkit-b # trailing\n'), [['rightkit-a'], ['rightkit-b']]);
  assert.throws(() => parseCrateLayers('Bad_Name\n'), /invalid crate name/);
  assert.throws(() => parseCrateLayers('rightkit-a\n\nrightkit-a\n'), /more than once/);
  assert.throws(() => parseCrateLayers('# nothing\n'), /names no crate/);
  const deps = { 'rightkit-c': ['rightkit-a'], 'rightkit-b': [] };
  const dependsOn = (name) => deps[name] ?? [];
  assert.deepEqual(deriveCrateLayers(['rightkit-c', 'rightkit-a', 'rightkit-b'], dependsOn), [['rightkit-a', 'rightkit-b'], ['rightkit-c']]);
  assert.throws(() => deriveCrateLayers(['rightkit-a', 'rightkit-b'], (name) => (name === 'rightkit-a' ? ['rightkit-b'] : ['rightkit-a'])), /cycle/);
  assert.deepEqual(checkCrateLayers([['rightkit-a', 'rightkit-b'], ['rightkit-c']], dependsOn), [['rightkit-a', 'rightkit-b'], ['rightkit-c']]);
  assert.throws(() => checkCrateLayers([['rightkit-a', 'rightkit-c']], dependsOn), /rightkit-c \(layer 1\) depends on rightkit-a \(layer 1\)/);
  assert.throws(() => checkCrateLayers([['rightkit-c'], ['rightkit-a']], dependsOn), /must be in an earlier layer/);
  const parsed = parseLocalPublishArgs('cargo', ['--local', '--crates', 'rightkit-a,rightkit-b', '--concurrency', '2', '--allow-ignored-units', 'rightkit-a'], '/w');
  assert.deepEqual([parsed.batch.crates, parsed.concurrency, parsed.allowIgnoredUnits, parsed.unit], [['rightkit-a', 'rightkit-b'], 2, ['rightkit-a'], undefined]);
  assert.equal(parseLocalPublishArgs('cargo', ['--local', '--crates-file', 'list.txt'], '/w').batch.file, path.resolve('/w', 'list.txt'));
  assert.equal(parseLocalPublishArgs('cargo', ['--local', '--crate', 'rightkit-a']).concurrency, 4);
  assert.throws(() => parseLocalPublishArgs('cargo', ['--local', '--crate', 'rightkit-a', '--crates', 'rightkit-b']), /cannot be combined/);
  assert.throws(() => parseLocalPublishArgs('cargo', ['--local', '--crates', 'rightkit-a', '--crates-file', 'f']), /not both/);
  assert.throws(() => parseLocalPublishArgs('cargo', ['--local', '--crates', 'rightkit-a,rightkit-a']), /more than once/);
  assert.throws(() => parseLocalPublishArgs('cargo', ['--local', '--crates', 'rightkit-a', '--concurrency', '0']), /--concurrency/);
  assert.throws(() => parseLocalPublishArgs('cargo', ['--local', '--crates', 'rightkit-a', '--concurrency', '9']), /--concurrency/);
  assert.throws(() => parseLocalPublishArgs('npm', ['--local', '--crates', 'a']), /unknown publish npm --local option/);
});

test('clippy for a batch keeps every per-crate flag: only crates of one workspace with the same feature-free arguments share an invocation', () => {
  const features = { 'rightkit-a': [], 'rightkit-b': ['--all-features'], 'rightkit-c': ['--features', 'x'], 'rightkit-d': ['--features', 'x'], 'rightkit-e': [] };
  const invocations = batchClippyInvocations(Object.keys(features), { featuresOf: (unit) => features[unit], assetGatedOf: (unit) => unit === 'rightkit-e' });
  assert.deepEqual(invocations.map((i) => i.args.join(' ')), [
    'clippy -p rightkit-a --message-format=json-render-diagnostics --no-deps --all-targets -- -D warnings',
    'clippy -p rightkit-b --message-format=json-render-diagnostics --no-deps --all-targets --all-features -- -D warnings',
    'clippy -p rightkit-c --message-format=json-render-diagnostics --no-deps --all-targets --features x -- -D warnings',
    'clippy -p rightkit-d --message-format=json-render-diagnostics --no-deps --all-targets --features x -- -D warnings',
    'clippy -p rightkit-e --message-format=json-render-diagnostics --no-deps --all-targets -- -D warnings',
  ]);
  // Every feature set of a crate is linted; duplicates collapse, and crates group only where no feature is named by hand (fa48d81b3, #1505).
  const sets = { 'rightkit-a': [[], ['--features', 'x']], 'rightkit-b': [[], ['--all-features']], 'rightkit-c': [['--features', 'x'], ['--features', 'x']] };
  const perSet = batchClippyInvocations(Object.keys(sets), { featureSetsOf: (unit) => sets[unit] });
  assert.deepEqual(perSet.map((i) => i.args.join(' ')), [
    'clippy -p rightkit-a -p rightkit-b --message-format=json-render-diagnostics --no-deps --all-targets -- -D warnings',
    'clippy -p rightkit-a --message-format=json-render-diagnostics --no-deps --all-targets --features x -- -D warnings',
    'clippy -p rightkit-b --message-format=json-render-diagnostics --no-deps --all-targets --all-features -- -D warnings',
    'clippy -p rightkit-c --message-format=json-render-diagnostics --no-deps --all-targets --features x -- -D warnings',
  ]);
  assert.deepEqual(perSet.map((i) => i.crates), [['rightkit-a', 'rightkit-b'], ['rightkit-a'], ['rightkit-b'], ['rightkit-c']]);
  const shared = batchClippyInvocations(['rightkit-a', 'rightkit-f'], {});
  assert.deepEqual(shared.map((i) => i.args.join(' ')), [
    'clippy -p rightkit-a -p rightkit-f --message-format=json-render-diagnostics --no-deps --all-targets -- -D warnings',
  ]);
  const apart = batchClippyInvocations(['rightkit-a', 'rightkit-f'], { workspaceOf: (unit) => `crates/${unit}` });
  assert.deepEqual(apart.map((i) => [i.workspace, i.crates]), [['crates/rightkit-a', ['rightkit-a']], ['crates/rightkit-f', ['rightkit-f']]]);
  assert.deepEqual(localTestPlan({ kind: 'cargo', unit: 'rightkit-a', dir: 'crates/rightkit-a', config: {}, batch: true }).steps.map((s) => s.args[0]), ['test', 'check', 'doc', 'doc']);
});

// The committed manifests of the batch: each crate is its own Cargo workspace (#1285), with no root or crates/ manifest.
const committedManifest = (file) => {
  const crate = /^crates\/([a-z0-9-]+)\/Cargo\.toml$/.exec(file)?.[1];
  return crate ? `[package]\nname = "${crate}"\nversion = "1.0.0"\n\n[workspace]\n` : null;
};
const gitForBatch = (args, cwd) => {
  // A crate's package folder is <root>/crates/<name>.
  if (args[1] === '--show-toplevel') return path.resolve(cwd, '../..');
  if (args[0] === 'rev-parse') return args[1] === 'HEAD' ? HEAD : TREE;
  if (args[0] === 'ls-tree') return committedManifest(args.at(-1)) === null ? '' : args.at(-1);
  if (args[0] === 'show') return committedManifest(args[1].slice(args[1].indexOf(':') + 1));
  return '';
};

function batchHarness(names, { flags = [], listArgs, over = {}, gateConfig = {}, testOutput = LIBTEST } = {}) {
  const root = tempRoot('rk-local-batch-test-');
  for (const name of names) fs.mkdirSync(path.join(root, 'crates', name), { recursive: true });
  fs.mkdirSync(path.join(root, 'ci'), { recursive: true });
  fs.writeFileSync(path.join(root, 'ci', 'gate.config.json'), JSON.stringify(gateConfig));
  fs.writeFileSync(path.join(root, 'ci', 'asset-gated.json'), '{}');
  const calls = []; const cwds = []; const events = []; const logs = []; const recorded = [];
  const gitFor = gitForBatch;
  const state = { active: 0, max: 0 };
  const deps = {
    requireDoor: () => ({}),
    log: (line) => logs.push(line), platform: 'darwin', arch: 'arm64', now: () => '2026-10-17T00:00:00.000Z',
    localBuildGranted: () => true, git: gitFor, registryHas: async () => false,
    readCargoPackage: (dir) => ({ name: path.basename(dir), version: '1.0.0' }),
    loadWorkspaceModules: async () => ({ results, checkNpmTarball: () => ({ problems: [] }) }),
    scanSecrets: () => [],
    batchDependencies: (unit) => (unit === 'rightkit-c' ? ['rightkit-a'] : []),
    run: async (command, args, options) => {
      calls.push(`${command} ${args.join(' ')}`);
      cwds.push({ call: `${command} ${args.join(' ')}`, cwd: options?.cwd });
      if (args[0] === 'package') {
        const unit = args[args.indexOf('-p') + 1];
        fs.mkdirSync(path.join(root, 'target', 'package'), { recursive: true });
        fs.writeFileSync(path.join(root, 'target', 'package', `${unit}-1.0.0.crate`), `crate-${unit}`);
      }
      if (args[0] === 'metadata') return { status: 0, stdout: JSON.stringify({ target_directory: path.join(root, 'target') }), stderr: '' };
      return { status: 0, stdout: args[0] === 'test' ? testOutput : '', stderr: '' };
    },
    enforceGate: (options) => {
      const gate = checkPublicationGate({ ...options, git: gitFor });
      assert.deepEqual(gate.missing, []);
      return gate;
    },
    runCargoPublish: async (options) => {
      state.active += 1; state.max = Math.max(state.max, state.active);
      events.push(`start ${options.crate}`);
      await new Promise((resolve) => setTimeout(resolve, 5));
      events.push(`done ${options.crate}`);
      state.active -= 1;
      return { name: options.crate, version: '1.0.0' };
    },
    recordPublished: (entry) => recorded.push(entry.name),
    ...over,
  };
  const args = [...(listArgs ? listArgs(root) : ['--crates', names.join(',')]), '--local', '--workspace', root, ...flags];
  return { run: () => runLocalPublish('cargo', args, deps), root, calls, cwds, events, logs, recorded, state };
}

const NAMES = ['rightkit-a', 'rightkit-b', 'rightkit-c'];
const evidencePathOf = (root, name) => path.join(root, 'release-evidence', 'gate', `cargo-${name}.json`);

test('batch: fmt, clippy and the secret scan run once before any publish; every crate keeps its own tests, check, evidence and publish', async () => {
  const h = batchHarness(NAMES);
  const result = await h.run();
  assert.deepEqual(result.results.map((r) => r.name).sort(), NAMES);
  assert.equal(h.calls[0], 'cargo fmt --all --check');
  // One recorded fmt check, run once in each crate's own Cargo workspace (#1285).
  assert.equal(h.calls.filter((c) => c.includes(' fmt ')).length, NAMES.length);
  assert.deepEqual(h.calls.filter((c) => c.includes(' clippy ')), NAMES.map((name) => `cargo clippy ${ONE()} -p ${name} --message-format=json-render-diagnostics --no-deps --all-targets -- -D warnings`));
  assert.deepEqual(h.cwds.filter((entry) => /^cargo (fmt|clippy) /.test(entry.call)).map((entry) => path.relative(h.root, entry.cwd)), [...NAMES, ...NAMES].map((name) => path.join('crates', name)));
  assert.ok(h.logs.findIndex((line) => /batch layer 1\/2/.test(line)) > h.logs.findIndex((line) => /batch secret-scan/.test(line)));
  for (const name of NAMES) {
    assert.equal(h.calls.filter((c) => c.startsWith(`cargo test ${ONE()} -p ${name} `)).length, 1);
    assert.equal(h.calls.filter((c) => c === `cargo check ${ONE()} -p ${name} --message-format=json-render-diagnostics --all-targets --all-features`).length, 1);
    assert.equal(h.calls.filter((c) => c.startsWith('cargo package') && c.includes(`-p ${name}`)).length, 1);
    const evidence = JSON.parse(fs.readFileSync(evidencePathOf(h.root, name), 'utf8'));
    const run = evidence.runs[0];
    assert.equal(run.commit, HEAD);
    assert.deepEqual(run.steps.map((s) => s.command.split(' ')[1]), ['test', 'check', 'doc', 'doc']);
    assert.deepEqual([run.batch.commit, run.batch.tree, run.batch.crates], [HEAD, TREE, NAMES]);
    assert.deepEqual(run.batch.checks.map((c) => c.name), ['fmt', 'secret-scan', 'clippy', 'clippy', 'clippy']);
    assert.ok(run.batch.checks.every((c) => c.ok === true && c.commit === HEAD && c.tree === TREE));
    assert.match(run.command, /cargo fmt --all --check/);
    assert.match(run.command, /cargo clippy -p rightkit-a /);
    // The gate accepts the written evidence, and it proves tests, clippy, fmt and the secret scan for this commit.
    const gate = checkPublicationGate({ kind: 'cargo', name, version: '1.0.0', packagePath: path.join(h.root, 'crates', name), evidencePath: evidencePathOf(h.root, name), git: gitForBatch });
    assert.deepEqual(gate.missing, []);
    assert.deepEqual(provenGateSteps(evidence, gate.workspace, {}), { tests: true, clippy: true, fmt: true, secretScan: true });
  }
  assert.deepEqual([...h.recorded].sort(), NAMES);
});

test('batch: crates of a layer overlap, and the next layer starts only after the previous one is done', async () => {
  const h = batchHarness(NAMES);
  await h.run();
  assert.equal(h.state.max, 2, 'a and b publish concurrently; c never overlaps them');
  const at = (event) => h.events.indexOf(event);
  assert.ok(at('start rightkit-c') > at('done rightkit-a') && at('start rightkit-c') > at('done rightkit-b'));
});

test('batch: --concurrency 1 serializes; a crates file fixes the layers and is checked against the dependencies', async () => {
  const serial = batchHarness(NAMES, { flags: ['--concurrency', '1'] });
  await serial.run();
  assert.equal(serial.state.max, 1);
  const filed = batchHarness(NAMES, { listArgs: (root) => { const file = path.join(root, 'layers.txt'); fs.writeFileSync(file, LAYER_FILE); return ['--crates-file', file]; } });
  await filed.run();
  assert.deepEqual(filed.events.filter((e) => e.startsWith('done')).slice(0, 2).sort(), ['done rightkit-a', 'done rightkit-b']);
  assert.equal(filed.events.at(-1), 'done rightkit-c');
  const wrong = batchHarness(NAMES, { listArgs: (root) => { const file = path.join(root, 'layers.txt'); fs.writeFileSync(file, 'rightkit-a\nrightkit-c\n\nrightkit-b\n'); return ['--crates-file', file]; } });
  await refused(wrong.run(), /must be in an earlier layer/);
  assert.deepEqual(wrong.calls, []);
});

test('batch: any failing batch check or precondition publishes nothing', async () => {
  const cases = [
    ['fmt', { run: async (command, args) => (args[0] === 'fmt' ? { status: 1, stdout: '', stderr: 'Diff in src/lib.rs' } : { status: 0, stdout: LIBTEST, stderr: '' }) }, /batch fmt failed.*Diff in src\/lib\.rs/s],
    ['clippy', { run: async (command, args) => (args[0] === 'clippy' ? { status: 101, stdout: '', stderr: 'error: unused' } : { status: 0, stdout: LIBTEST, stderr: '' }) }, /batch clippy failed.*unused/s],
    ['secret scan', { scanSecrets: (dir) => (dir.endsWith('rightkit-b') ? ['.env'] : []) }, /batch secret scan rejected: rightkit-b: \.env/],
    ['registry', { registryHas: async ({ name }) => name === 'rightkit-b' }, /already on the crates\.io registry: rightkit-b@1\.0\.0/],
    ['dirty', { git: (args) => (args[0] === 'status' ? ' M crates/rightkit-a/src/lib.rs' : gitForBatch(args)) }, /tree is not clean/],
    ['dirty gate config', { git: (args) => (args[0] === 'status' && args.includes('ci/gate.config.json') ? ' M ci/gate.config.json' : gitForBatch(args)) }, /tree is not clean.*gate config/],
    ['moved HEAD', { git: (() => { let heads = 0; return (args) => (args[0] === 'rev-parse' && args[1] === 'HEAD' && heads++ >= 1 ? 'c'.repeat(40) : gitForBatch(args)); })() }, /HEAD moved/],
    ['moved tree', { git: (() => { let trees = 0; return (args) => (args[0] === 'rev-parse' && args[1] !== 'HEAD' && trees++ >= 1 ? 'd'.repeat(40) : gitForBatch(args)); })() }, /differs from the batch tree/],
  ];
  for (const [label, over, pattern] of cases) {
    const h = batchHarness(['rightkit-a', 'rightkit-b'], { over });
    await refused(h.run(), pattern);
    assert.deepEqual(h.events, [], `${label}: nothing may be published`);
    assert.equal(fs.existsSync(path.join(h.root, 'release-evidence')), false, `${label}: no evidence`);
  }
});

test('batch: a dirty or untracked consumer directory of a LATER layer refuses before anything runs or publishes (0.4.1 review A4, A5)', async () => {
  const gateConfig = { rust: { 'rightkit-c': { consumerRows: [{ manifestPath: 'ci/consumers/c-check/Cargo.toml' }] } } };
  const stage = (over) => {
    const h = batchHarness(NAMES, { gateConfig, over });
    fs.mkdirSync(path.join(h.root, 'ci', 'consumers', 'c-check'), { recursive: true });
    fs.writeFileSync(path.join(h.root, 'ci', 'consumers', 'c-check', 'Cargo.toml'), '[package]\n');
    fs.writeFileSync(path.join(h.root, 'ci', 'consumers', 'c-check', 'Cargo.lock'), '');
    return h;
  };
  // rightkit-c depends on rightkit-a, so it is in layer 2: the refusal must come before layer 1 publishes.
  const dirty = stage({ git: (args) => (args[0] === 'status' && args.includes('ci/consumers/c-check') ? ' M ci/consumers/c-check/Cargo.lock' : gitForBatch(args)) });
  await refused(dirty.run(), /tree is not clean.*consumer directory/);
  assert.deepEqual(dirty.calls, []);
  assert.deepEqual(dirty.events, []);
  assert.equal(fs.existsSync(path.join(dirty.root, 'release-evidence')), false);
  const untracked = stage({ git: (args) => (args[0] === 'ls-files' ? null : gitForBatch(args)) });
  await refused(untracked.run(), /consumer row file ci\/consumers\/c-check\/Cargo\.toml is not tracked by git/);
  assert.deepEqual(untracked.calls, []);
  assert.deepEqual(untracked.events, []);
  // Clean and tracked: the batch runs and the row is checked for the layer-2 crate only.
  const clean = stage({});
  await clean.run();
  assert.equal(clean.calls.filter((c) => c.includes('--manifest-path ci/consumers/c-check/Cargo.toml')).length, 1);
});

test('batch: a crate failure stops the next layer, lets the running sibling finish and reports what published', async () => {
  const h = batchHarness(NAMES, {
    over: { runCargoPublish: async (options) => { if (options.crate === 'rightkit-a') throw new Error('upload refused'); return { name: options.crate, version: '1.0.0' }; } },
  });
  await refused(h.run(), /batch stopped in layer 1\/2; published so far: rightkit-b@1\.0\.0\n- rightkit-a: upload refused/);
  assert.equal(h.calls.some((c) => c.startsWith(`cargo test ${ONE()} -p rightkit-c `)), false, 'layer 2 never started');
  assert.equal(h.calls.some((c) => c.startsWith(`cargo test ${ONE()} -p rightkit-a `)), true, 'layer 1 did test');
});

test('batch: ignored tests are refused unless the unit is named in --allow-ignored-units', async () => {
  await refused(batchHarness(['rightkit-a'], { testOutput: IGNORED }).run(), /1 ignored test\(s\); an ignored test is not a pass/);
  const allowed = batchHarness(['rightkit-a', 'rightkit-b'], { testOutput: IGNORED, flags: ['--allow-ignored-units', 'rightkit-a,rightkit-b'] });
  await allowed.run();
  assert.equal(JSON.parse(fs.readFileSync(evidencePathOf(allowed.root, 'rightkit-a'), 'utf8')).runs[0].allowIgnored, true);
  const partly = batchHarness(['rightkit-a', 'rightkit-b'], { testOutput: IGNORED, flags: ['--allow-ignored-units', 'rightkit-a'] });
  await refused(partly.run(), /rightkit-b: .*ignored test/s);
});

test('batch: versions-file writes never overlap', async () => {
  let inside = 0; let overlapped = false;
  const h = batchHarness(['rightkit-a', 'rightkit-b'], { over: { recordPublished: async () => { inside += 1; if (inside > 1) overlapped = true; await new Promise((resolve) => setTimeout(resolve, 5)); inside -= 1; } } });
  await h.run();
  assert.equal(overlapped, false);
});

test('batch: the secret scan covers every crate directory and the receipt records it', async () => {
  const scanned = [];
  const h = batchHarness(['rightkit-a', 'rightkit-b'], { over: { scanSecrets: (dir) => { scanned.push(path.basename(dir)); return []; } } });
  await h.run();
  assert.deepEqual(scanned, ['rightkit-a', 'rightkit-b']);
  const check = JSON.parse(fs.readFileSync(evidencePathOf(h.root, 'rightkit-a'), 'utf8')).runs[0].batch.checks.find((c) => c.name === 'secret-scan');
  assert.deepEqual(check.crates, ['rightkit-a', 'rightkit-b']);
});

// ---- the async Cargo runner ----
const fakeChild = ({ out = '', err = '', code = 0, hang = false } = {}) => {
  const child = new EventEmitter();
  child.stdout = new EventEmitter(); child.stderr = new EventEmitter();
  child.kill = () => { setImmediate(() => child.emit('close', null, 'SIGKILL')); };
  if (!hang) setImmediate(() => { child.stdout.emit('data', Buffer.from(out)); child.stderr.emit('data', Buffer.from(err)); child.emit('close', code, null); });
  return child;
};

test('spawnCollect resolves status, output and errors without rejecting', async () => {
  const seen = [];
  const good = await spawnCollect('x', ['a'], { cwd: '/w', encoding: 'utf8', stdio: 'inherit' }, { spawnAsync: (command, args, options) => { seen.push(options.stdio); return fakeChild({ out: 'out', err: 'err' }); } });
  assert.deepEqual([good.status, good.stdout, good.stderr, good.error], [0, 'out', 'err', undefined]);
  assert.deepEqual(seen, [['ignore', 'pipe', 'pipe']]);
  assert.equal((await spawnCollect('x', [], {}, { spawnAsync: () => fakeChild({ code: 3 }) })).status, 3);
  assert.match((await spawnCollect('x', [], {}, { spawnAsync: () => { throw new Error('ENOENT'); } })).error.message, /ENOENT/);
  assert.match((await spawnCollect('x', [], { maxBuffer: 2 }, { spawnAsync: () => fakeChild({ out: 'abcdef' }) })).error.message, /maxBuffer/);
  assert.match((await spawnCollect('x', [], { timeout: 5 }, { spawnAsync: () => fakeChild({ hang: true }) })).error.message, /timed out/);
});

test('runCargoAsync takes the same invocation decision as runCargoSync, then runs it asynchronously', async () => {
  const spawned = [];
  const spawnAsync = async (command, args) => { spawned.push([command, ...args]); return { status: 0, stdout: 'x', stderr: '' }; };
  const linux = await runCargoAsync(['test', '-p', 'a'], { env: { PATH: '/usr/bin' } }, { platform: 'linux', exists: () => false, spawnAsync });
  assert.deepEqual([linux.status, linux.stdout, spawned], [0, 'x', [['cargo', 'test', '-p', 'a']]]);
  // The Mac never falls back to direct Cargo: no client means unavailable, and nothing is spawned.
  spawned.length = 0;
  const mac = await runCargoAsync(['test'], { env: { PATH: '/usr/bin' } }, { platform: 'darwin', exists: () => false, spawnAsync });
  assert.equal(mac.error.code, 'RK_BROKER_UNAVAILABLE');
  assert.deepEqual(spawned, []);
});

test('batchCargoExecute echoes inherited output under the crate name and leaves captured output to the caller', async () => {
  const lines = [];
  const sink = { write: (line) => lines.push(line) };
  const seen = [];
  const execute = batchCargoExecute('rightkit-a', { run: async (args, options) => { seen.push(options.timeout > 0); return { status: 0, stdout: 'one\ntwo\n', stderr: 'warn\n' }; }, out: sink, err: sink });
  const inherited = await execute('cargo', ['publish'], { cwd: '/w', stdio: 'inherit' });
  assert.equal(inherited.status, 0);
  assert.deepEqual(lines, ['[rightkit-a] one\n', '[rightkit-a] two\n', '[rightkit-a] warn\n']);
  lines.length = 0;
  const captured = await execute('cargo', ['metadata'], { cwd: '/w', stdio: 'pipe' });
  assert.equal(captured.stdout, 'one\ntwo\n');
  assert.deepEqual([lines, seen], [[], [true, true]]);
});

// ---- Windows host (win32-only policy): crates only, same gate ----
test('win32: a crate publishes from Windows with win32-only evidence the unchanged gate accepts, and no token is passed', async () => {
  const root = workspace({ kind: 'cargo', gateConfig: { rust: { 'rightkit-demo': { os: ['windows'], featureSets: [['--all-features']] } } } });
  const h = harness(root, 'cargo', { platform: 'win32', arch: 'x64' });
  const result = await h.run();
  assert.ok(h.logs.some((line) => /local-build grant, win32-only policy\)/.test(line)));
  assert.ok(!h.logs.some((line) => /darwin-only/.test(line)));
  const evidence = JSON.parse(fs.readFileSync(result.evidencePath, 'utf8'));
  assert.equal(evidence.hostPolicy, 'win32-only');
  assert.equal(evidence.hostPolicyReason, LOCAL_WIN32_HOST_POLICY_REASON);
  assert.equal(evidence.runs.length, 1);
  assert.deepEqual([evidence.runs[0].host.os, evidence.runs[0].host.arch, evidence.runs[0].operator, evidence.runs[0].failed, evidence.runs[0].passed], ['win32', 'x64', 'agent (local-build grant)', 0, 12]);
  assert.equal(evidence.artifactSha256, crypto.createHash('sha256').update('crate-bytes').digest('hex'));
  const gate = checkPublicationGate({ kind: 'cargo', name: 'rightkit-demo', version: '1.2.3', packagePath: path.join(root, 'crates/rightkit-demo'), evidencePath: result.evidencePath, git: (args) => (args[0] === 'rev-parse' ? HEAD : '') });
  assert.deepEqual(gate.missing, []);
  // The evidence proves its tests and clippy on the Windows host, so the publisher need not repeat them.
  assert.deepEqual(provenGateSteps(evidence), { tests: true, clippy: true, fmt: false, secretScan: false });
  // Windows publishes with the credential cargo stores itself: no argument carries a token, none is logged.
  assert.ok(h.calls.every((c) => !c.args.some((arg) => /--token|^cargo_/i.test(arg))));
  const call = h.published.find((entry) => entry.crate);
  assert.equal(call.evidence, result.evidencePath);
  assert.equal(call.trustEvidenceSteps, true);
  assert.ok(!('token' in call));
});

test('win32: refused without the grant, for npm (Keychain token and signed helper are Mac only) and on other hosts; nothing is written', async () => {
  const cargoRoot = workspace({ kind: 'cargo' });
  await refused(harness(cargoRoot, 'cargo', { platform: 'win32', localBuildGranted: () => false }).run(), /local-build grant/);
  await refused(harness(cargoRoot, 'cargo', { platform: 'freebsd' }).run(), /darwin-only.*win32-only.*linux-direct.*this host is freebsd/);
  await refused(harness(workspace(), 'npm', { platform: 'linux' }).run(), /uploads only through publish-local npm; on linux it qualifies/);
  await refused(harness(cargoRoot, 'cargo', { platform: 'linux' }).run(), /Linux direct origin qualifies only \(--qualify-only\)/);
  assert.equal(fs.existsSync(path.join(cargoRoot, 'release-evidence')), false);
  const npmRoot = workspace();
  const npm = harness(npmRoot, 'npm', { platform: 'win32' });
  await refused(npm.run(), /uploads only through publish-local npm; on win32 it qualifies/);
  assert.deepEqual(npm.calls, []);
  assert.deepEqual(npm.published, []);
  assert.equal(fs.existsSync(path.join(npmRoot, 'release-evidence')), false);
});

test('win32: the gate still stops a failing test, a skipped test and a registry-published version on Windows', async () => {
  const root = workspace({ kind: 'cargo' });
  const failing = harness(root, 'cargo', { platform: 'win32', run: (command, args) => (args[0] === 'test' ? { status: 101, stdout: 'test result: FAILED. 1 passed; 1 failed; 0 ignored', stderr: 'boom' } : { status: 0, stdout: '', stderr: '' }) });
  await refused(failing.run(), /step failed.*cargo test -p rightkit-demo/s);
  const skipped = harness(root, 'cargo', { platform: 'win32', run: (command, args) => ({ status: 0, stdout: args[0] === 'test' ? `${LIBTEST}SKIP needs sibling\n` : '', stderr: '' }) });
  await refused(skipped.run(), /not qualified/);
  await refused(harness(root, 'cargo', { platform: 'win32', registryHas: async () => true }).run(), /already on the crates\.io registry/);
  assert.deepEqual([failing.published, skipped.published], [[], []]);
  assert.equal(fs.existsSync(path.join(root, 'release-evidence')), false);
});

test('win32: localTestPlan honours the gate config host names for each platform', () => {
  const only = (os, platform) => () => localTestPlan({ kind: 'cargo', unit: 'rightkit-demo', dir: 'x', config: { rust: { 'rightkit-demo': { os } } }, platform });
  assert.doesNotThrow(only(['windows'], 'win32'));
  assert.doesNotThrow(only(['macos', 'windows'], 'win32'));
  assert.throws(only(['macos'], 'win32'), /restricted to macos by ci\/gate\.config\.json; it cannot be qualified on this Windows host/);
  assert.throws(only(['windows'], 'darwin'), /restricted to windows.*this Mac/);
  assert.doesNotThrow(only(['macos'], 'darwin'));
});

test('win32 batch: win32-only evidence per crate with the batch receipt, gate accepted, an OS-restricted crate refused up front', async () => {
  const h = batchHarness(NAMES, { over: { platform: 'win32', arch: 'x64' } });
  const result = await h.run();
  assert.deepEqual(result.results.map((r) => r.name).sort(), NAMES);
  assert.ok(h.logs.some((line) => /cargo batch: 3 crate\(s\).*local-build grant, win32-only policy\)/.test(line)));
  for (const name of NAMES) {
    const evidence = JSON.parse(fs.readFileSync(evidencePathOf(h.root, name), 'utf8'));
    assert.equal(evidence.hostPolicy, 'win32-only');
    assert.deepEqual([evidence.runs.length, evidence.runs[0].host.os], [1, 'win32']);
    const gate = checkPublicationGate({ kind: 'cargo', name, version: '1.0.0', packagePath: path.join(h.root, 'crates', name), evidencePath: evidencePathOf(h.root, name), git: gitForBatch });
    assert.deepEqual(gate.missing, []);
    assert.deepEqual(provenGateSteps(evidence, gate.workspace, {}), { tests: true, clippy: true, fmt: true, secretScan: true });
  }
  const restricted = batchHarness(NAMES, { over: { platform: 'win32' }, gateConfig: { rust: { 'rightkit-b': { os: ['macos'] } } } });
  await refused(restricted.run(), /rightkit-b is restricted to macos.*this Windows host/);
  assert.deepEqual(restricted.calls, []);
});


test('Cargo JSON compiler artifacts preserve libtest counts, failures and skip evidence', () => {
  const scanner = new results.ResultScanner();
  const artifact = JSON.stringify({ reason: 'compiler-artifact', package_id: 'rightkit-demo 1.2.3', filenames: ['/scratch/target/debug/deps/demo'], executable: '/scratch/target/debug/deps/demo', fresh: true });
  scanner.push(`${artifact}\n${JSON.stringify({ reason: 'build-finished', success: true })}\ntest result: ok. 7 passed; 0 failed; 1 ignored;`);
  scanner.push(' 0 measured; 0 filtered out\n[fixture] SKIP unavailable asset\n');
  assert.deepEqual(scanner.finish(), { executed: 7, failed: 0, ignored: 1, skipped: 1, binaries: 1 });
  const failure = new results.ResultScanner();
  failure.push(`${artifact}\ntest result: FAILED. 2 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n`);
  assert.equal(failure.finish().failed, 1);
});

test('structured output remains a Cargo option before libtest or clippy arguments', () => {
  const plan = localTestPlan({ kind: 'cargo', unit: 'rightkit-demo', dir: 'crates/rightkit-demo', config: { rust: { 'rightkit-demo': { alsoSerial: true } } } });
  for (const step of plan.steps) {
    const index = step.args.indexOf('--message-format=json-render-diagnostics');
    assert.ok(index > 0);
    const separator = step.args.indexOf('--');
    assert.ok(separator < 0 || index < separator);
    assert.equal(step.args.filter((arg) => arg.startsWith('--message-format')).length, 1);
  }
});

test('qualification-only requires an explicit new bundle and one cargo crate', () => {
  const base = ['--local', '--crate', 'rightkit-demo', '--qualify-only'];
  assert.throws(() => parseLocalPublishArgs('cargo', base), /requires --bundle/);
  assert.throws(() => parseLocalPublishArgs('cargo', ['--local', '--crates', 'rightkit-demo', '--qualify-only', '--bundle', 'out']), /requires one --crate/);
  assert.throws(() => parseLocalPublishArgs('cargo', ['--local', '--crate', 'rightkit-demo', '--bundle', 'out']), /requires --qualify-only/);
  const parsed = parseLocalPublishArgs('cargo', [...base, '--bundle', 'out'], '/scratch');
  assert.equal(parsed.qualifyOnly, true);
  assert.equal(parsed.bundleDir, path.resolve('/scratch', 'out'));
});

test('npm qualification bundles exact gated bytes without upload or feed mutation', async () => {
  const root = workspace();
  const feed = path.join(root, 'packages/release/rightkit-versions.json');
  fs.mkdirSync(path.dirname(feed), { recursive: true });
  const feedText = JSON.stringify({ stagedNpm: { '@rightkit/demo': '1.2.3' } });
  fs.writeFileSync(feed, feedText);
  const h = harness(root, 'npm', { git: (args) => args[0] === 'rev-parse' ? HEAD : args[0] === 'show' ? feedText : '' });
  const bundle = path.join(root, 'qualified');
  const result = await runLocalPublish('npm', ['--local', '--package', '@rightkit/demo', '--workspace', root, '--qualify-only', '--bundle', bundle], h.deps);
  const bytes = fs.readFileSync(result.artifactFile);
  const evidence = JSON.parse(fs.readFileSync(result.evidencePath, 'utf8'));
  assert.equal(result.qualifiedOnly, true);
  assert.equal(evidence.artifactSha256, crypto.createHash('sha256').update(bytes).digest('hex'));
  assert.equal(result.artifactSha256, evidence.artifactSha256);
  assert.equal(fs.readFileSync(feed, 'utf8'), feedText);
  assert.deepEqual(h.published, []);
  assert.ok(!h.calls.some(({ command }) => command === 'cargo'));
});

test('a Linux direct origin qualifies npm packages (no upload, no Keychain), @rightkit/release included', async () => {
  const root = workspace();
  const feed = path.join(root, 'packages/release/rightkit-versions.json');
  fs.mkdirSync(path.dirname(feed), { recursive: true });
  const feedText = JSON.stringify({ stagedNpm: { '@rightkit/demo': '1.2.3' } });
  fs.writeFileSync(feed, feedText);
  const h = harness(root, 'npm', { platform: 'linux', git: (args) => args[0] === 'rev-parse' ? HEAD : args[0] === 'show' ? feedText : '' });
  const result = await runLocalPublish('npm', ['--local', '--package', '@rightkit/demo', '--workspace', root, '--qualify-only', '--bundle', path.join(root, 'qualified')], h.deps);
  assert.equal(result.qualifiedOnly, true);
  assert.equal(JSON.parse(fs.readFileSync(result.evidencePath, 'utf8')).hostPolicy, 'linux-direct');
  assert.deepEqual(h.published, []);
  // Only --qualify-only reaches Linux: an upload (no --qualify-only) is still the Mac's.
  await refused(harness(root, 'npm', { platform: 'linux' }).run(), /uploads only through publish-local npm; on linux it qualifies/);
});

test('a Linux direct origin qualifies @rightkit/release without building or signing the swap helper', async () => {
  const root = workspace();
  const unitDir = path.join(root, 'packages/release');
  fs.mkdirSync(unitDir, { recursive: true });
  fs.writeFileSync(path.join(unitDir, 'package.json'), JSON.stringify({ name: '@rightkit/release', version: '0.6.9', scripts: { test: 'node --test' } }));
  const feedText = JSON.stringify({ stagedNpm: { '@rightkit/release': '0.6.9' } });
  fs.writeFileSync(path.join(unitDir, 'rightkit-versions.json'), feedText);
  const bare = tgzOf([{ path: 'package/package.json', data: '{}' }, { path: 'package/index.mjs', data: 'export {};\n' }]);
  const h = harness(root, 'npm', {
    platform: 'linux',
    git: (args) => args[0] === 'rev-parse' ? HEAD : args[0] === 'show' ? feedText : '',
    prepareSwapHelper: () => { throw new Error('a Linux origin must not build the helper'); },
    run: (command, args) => {
      if (args.includes('--pack-destination')) fs.writeFileSync(path.join(args[args.indexOf('--pack-destination') + 1], 'rightkit-release-0.6.9.tgz'), bare);
      return { status: 0, stdout: args.includes('test') ? LIBTEST : '', stderr: '' };
    },
  });
  const result = await runLocalPublish('npm', ['--local', '--package', '@rightkit/release', '--workspace', root, '--qualify-only', '--bundle', path.join(root, 'qualified')], h.deps);
  assert.equal(result.qualifiedOnly, true);
  assert.deepEqual(result.contentExcluded, [], 'the archive held neither the helper nor its receipt, and says so');
  assert.equal(result.contentSha256, npmContentDigest(bare, { exclude: ['package/bin/darwin/rightkit-swap', 'package/bin/darwin/rightkit-swap.sign.json'] }).contentSha256);
  assert.equal(JSON.parse(fs.readFileSync(result.evidencePath, 'utf8')).hostPolicy, 'linux-direct');
  assert.deepEqual(h.published, []);
});

test('npm qualification refuses an uncommitted or unstaged feed before packing', async () => {
  const root = workspace();
  const feed = path.join(root, 'packages/release/rightkit-versions.json');
  fs.mkdirSync(path.dirname(feed), { recursive: true });
  const feedText = JSON.stringify({ stagedNpm: { '@rightkit/demo': '1.2.2' } });
  fs.writeFileSync(feed, feedText);
  const argv = ['--local', '--package', '@rightkit/demo', '--workspace', root, '--qualify-only', '--bundle', path.join(root, 'qualified')];
  const h = harness(root, 'npm', { git: (args) => args[0] === 'rev-parse' ? HEAD : args[0] === 'show' ? feedText : '' });
  await refused(runLocalPublish('npm', argv, h.deps), /stage the version/);
  h.deps.git = (args) => args[0] === 'rev-parse' ? HEAD : args[0] === 'show' ? '{}' : '';
  await refused(runLocalPublish('npm', argv, h.deps), /must match the committed HEAD/);
  assert.equal(h.calls.length, 0);
});

test('release npm qualification prepares the signed swap helper before packing', async () => {
  const root = workspace();
  const unitDir = path.join(root, 'packages/release');
  fs.mkdirSync(unitDir, { recursive: true });
  fs.writeFileSync(path.join(unitDir, 'package.json'), JSON.stringify({ name: '@rightkit/release', version: '0.6.9', scripts: { test: 'node --test' } }));
  const feedText = JSON.stringify({ stagedNpm: { '@rightkit/release': '0.6.9' } });
  fs.writeFileSync(path.join(unitDir, 'rightkit-versions.json'), feedText);
  let prepared = false;
  const h = harness(root, 'npm', {
    git: (args) => args[0] === 'rev-parse' ? HEAD : args[0] === 'show' ? feedText : '',
    // The helper and its receipt are written into the unit's own directory of the snapshot (declared stage outputs), never a scratch copy.
    prepareSwapHelper: ({ packageDir }) => { assert.equal(packageDir, unitDir); prepared = true; },
    run: (command, args) => {
      if (args.includes('--pack-destination')) {
        assert.equal(prepared, true);
        // The pack runs from the snapshot: a RELATIVE --dir (a snapshot-bound adapter job refuses an absolute one); only --pack-destination is scratch.
        assert.deepEqual((args[0] === 'run' ? args.slice(3) : args).slice(0, 3), ['--dir', 'packages/release', 'pack']);
        fs.writeFileSync(path.join(args[args.indexOf('--pack-destination') + 1], 'rightkit-release-0.6.9.tgz'), RELEASE_TGZ);
      }
      return { status: 0, stdout: args.includes('test') ? LIBTEST : '', stderr: '' };
    },
  });
  const result = await runLocalPublish('npm', ['--local', '--package', '@rightkit/release', '--workspace', root, '--qualify-only', '--bundle', path.join(root, 'qualified')], h.deps);
  assert.equal(prepared, true);
  assert.deepEqual(fs.readFileSync(result.artifactFile), RELEASE_TGZ);
  // The qualification records the archive's content digest with the swap helper and its signing receipt left out (and recorded as present).
  assert.equal(result.contentSha256, npmContentDigest(RELEASE_TGZ, { exclude: ['package/bin/darwin/rightkit-swap', 'package/bin/darwin/rightkit-swap.sign.json'] }).contentSha256);
  assert.deepEqual(result.contentExcluded, ['package/bin/darwin/rightkit-swap', 'package/bin/darwin/rightkit-swap.sign.json']);
  assert.deepEqual(h.published, []);
});

test('unit stages reject forged authority and changed inputs, stop at boundaries, and reject changed archives', { skip: process.platform !== 'darwin' ? 'macOS only' : needsRealHost('runs stub programs named pnpm and rustright, which a closed run refuses to execute') }, async () => {
  const root = workspace();
  const bin = tempRoot('rk-unit-bin-');
  const git = (...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8' }).trim();
  git('init', '-q');
  git('config', 'user.email', 'test@example.invalid');
  git('config', 'user.name', 'Test');
  git('remote', 'add', 'origin', 'https://github.com/test/unit.git');
  fs.writeFileSync(path.join(root, '.rightkit-local-build.json'), JSON.stringify({ allow: 'build-test-publish', repository: 'test/unit' }));
  fs.mkdirSync(path.join(root, 'scripts/ci'), { recursive: true });
  fs.writeFileSync(path.join(root, 'scripts/ci/test-results.mjs'), `export * from ${JSON.stringify(pathToFileURL(path.resolve(import.meta.dirname, '../../scripts/ci/test-results.mjs')).href)};\n`);
  fs.writeFileSync(path.join(root, 'scripts/ci/upload.mjs'), 'export const checkNpmTarball = () => ({ problems: [] });\n');
  git('add', '.'); git('commit', '-qm', 'fixture');
  fs.writeFileSync(path.join(bin, 'npm'), '#!/bin/sh\necho "404 Not Found" >&2\nexit 1\n', { mode: 0o755 });
  fs.writeFileSync(path.join(bin, 'pnpm'), `#!/bin/sh\nprintf '%s\\n' "$*" >> "$RK_TEST_UNIT_LOG"\nprintf '%s\\n' "\${RUSTRIGHT_ATTEST_NONCE:-none}:\${RIGHTKIT_ATTEST_STAGE_NONCE:-none}" >> "$RK_TEST_UNIT_NONCE"\nprintf 'rustright: request %s-0000-4000-8000-000000000000\\n' "$(printf %08d $$)" >&2\ncase "$*" in *--pack-destination*) while [ "$1" != "--pack-destination" ]; do shift; done; printf '%s' "$2" > "$RK_TEST_UNIT_SCRATCH"; cp "$RK_TEST_UNIT_TGZ" "$2/rightkit-demo-1.2.3.tgz";; *test*) printf '%s\\n' '${LIBTEST.trim()}';; esac\n`, { mode: 0o755 });
  // pnpm steps are rightkit-pnpm broker jobs: a fixture rustright client drops `run rightkit-pnpm --` and runs the fixture pnpm.
  fs.writeFileSync(path.join(bin, 'rustright'), '#!/bin/sh\n[ "$1 $2 $3" = "run rightkit-pnpm --" ] || exit 97\nshift 3\nexec "$(dirname "$0")/pnpm" "$@"\n', { mode: 0o755 });
  const oldPath = process.env.PATH;
  const oldLog = process.env.RK_TEST_UNIT_LOG; const oldScratch = process.env.RK_TEST_UNIT_SCRATCH;
  const oldNonce = process.env.RK_TEST_UNIT_NONCE; const oldTgz = process.env.RK_TEST_UNIT_TGZ;
  process.env.RK_TEST_UNIT_LOG = path.join(bin, 'calls'); process.env.RK_TEST_UNIT_SCRATCH = path.join(bin, 'scratch');
  process.env.RK_TEST_UNIT_NONCE = path.join(bin, 'nonces'); process.env.RK_TEST_UNIT_TGZ = path.join(bin, 'demo.tgz');
  fs.writeFileSync(process.env.RK_TEST_UNIT_TGZ, DEMO_TGZ);
  process.env.PATH = `${bin}${path.delimiter}${oldPath}`;
  const commit = git('rev-parse', 'HEAD'); const tree = git('rev-parse', 'HEAD^{tree}');
  const commonDir = path.resolve(root, git('rev-parse', '--git-common-dir'));
  const bundle = path.join(tempRoot('rk-unit-bundle-'), 'bundle');
  const argv = ['--local', '--package', '@rightkit/demo', '--workspace', root, '--qualify-only', '--bundle', bundle];
  const runs = [];
  const door = (stage, overrides = {}) => { const run = startRun({ commonDir, commit, tree, stage, ...overrides }); runs.push(run); return { ...process.env, ...run.env }; };
  try {
    await assert.rejects(packageLocalUnit({}, { env: door('package') }), /completed compile/);
    await assert.rejects(compileLocalUnit('npm', argv, { env: {} }), /one door/);
    await assert.rejects(compileLocalUnit('npm', argv, { env: { RK_GATE_RUN: 'f'.repeat(32) } }), /no live door run/);
    await assert.rejects(compileLocalUnit('npm', argv, { env: door('package') }), /own live door run/);
    await assert.rejects(compileLocalUnit('npm', argv, { env: door('compile', { tree: 'b'.repeat(40) }) }), /own live door run/);
    fs.appendFileSync(path.join(root, 'packages/demo/package.json'), ' ');
    await assert.rejects(compileLocalUnit('npm', argv, { env: door('compile') }), /clean tracked checkout/);
    git('checkout', '--', 'packages/demo/package.json');
    const stale = await compileLocalUnit('npm', argv, { env: door('compile') });
    git('commit', '--allow-empty', '-qm', 'new head');
    await assert.rejects(packageLocalUnit(stale, { env: door('package') }), /HEAD or tree changed/);
    git('reset', '--hard', '-q', commit);
    const state = await compileLocalUnit('npm', argv, { env: door('compile') });
    assert.equal(fs.existsSync(bundle), false);
    // Each stage hands over the broker request ids its own jobs printed (the unit gate fetches their signed receipts): compile's on the
    // state, package's on its result, never each other's.
    const compileIds = localUnitCompileRequests(state);
    assert.ok(compileIds.length >= 1 && compileIds.every((id) => /^[0-9a-f]{8}-0000-4000-8000-000000000000$/.test(id)), compileIds.join());
    const packed = await packageLocalUnit(state, { env: door('package') });
    assert.equal(packed.brokerRequests.length, 1);
    assert.ok(!compileIds.includes(packed.brokerRequests[0]));
    assert.deepEqual(fs.readFileSync(packed.artifactFile), DEMO_TGZ);
    assert.equal(packed.contentSha256, npmContentDigest(DEMO_TGZ).contentSha256, 'an npm unit hands over its archive\'s content digest');
    assert.deepEqual(packed.contentExcluded, [], 'and no excluded entry for a unit that has none');
    // No stage nonce in the environment: no pnpm job is given one.
    assert.ok(fs.readFileSync(process.env.RK_TEST_UNIT_NONCE, 'utf8').split('\n').filter(Boolean).every((l) => l === 'none:none'));
    assert.equal(fs.existsSync(path.join(bundle, 'gate.json')), false);
    fs.writeFileSync(packed.artifactFile, 'changed');
    await assert.rejects(qualifyLocalUnit(state, { env: door('qualify') }), /archive changed after packaging/);
    assert.equal(fs.existsSync(fs.readFileSync(process.env.RK_TEST_UNIT_SCRATCH, 'utf8')), false);
    await assert.rejects(qualifyLocalUnit(state, { env: door('qualify') }), /completed package/);
    await closeLocalUnit(state);
    const nextBundle = path.join(tempRoot('rk-unit-bundle-'), 'bundle');
    fs.writeFileSync(process.env.RK_TEST_UNIT_NONCE, '');
    // A release-bound stage hands its steps the stage nonce in RIGHTKIT_ATTEST_STAGE_NONCE, which is no carrier variable. No pnpm job is given
    // it as RUSTRIGHT_ATTEST_NONCE any more: in a snapshot stage every pnpm step is a carried adapter request that derives its own per-call nonce
    // from the stage nonce (snapshot-broker.mjs carryBrokerAdapter), in the compile and the package stage.
    const stageNonce = 'ab'.repeat(32);
    const second = await compileLocalUnit('npm', [...argv.slice(0, -1), nextBundle], { env: { ...door('compile'), RIGHTKIT_ATTEST_STAGE_NONCE: stageNonce } });
    const beforePack = fs.readFileSync(process.env.RK_TEST_UNIT_LOG, 'utf8').split('\n').filter(Boolean).length;
    const packedAgain = await packageLocalUnit(second, { env: { ...door('package'), RIGHTKIT_ATTEST_STAGE_NONCE: stageNonce } });
    const seenNonces = fs.readFileSync(process.env.RK_TEST_UNIT_NONCE, 'utf8').split('\n').filter(Boolean);
    assert.ok(seenNonces.length >= 2 && seenNonces.every((l) => l === `none:${stageNonce}`), seenNonces.join());
    const qualified = await qualifyLocalUnit(second, { env: door('qualify') });
    assert.equal(qualified.contentSha256, packedAgain.contentSha256);
    assert.equal(qualified.artifactSha256, packedAgain.artifactSha256);
    assert.equal(JSON.parse(fs.readFileSync(qualified.evidencePath, 'utf8')).artifactSha256, packedAgain.artifactSha256);
    assert.equal(fs.readFileSync(process.env.RK_TEST_UNIT_LOG, 'utf8').split('\n').filter(Boolean).length, beforePack + 1);
    assert.equal(fs.existsSync(fs.readFileSync(process.env.RK_TEST_UNIT_SCRATCH, 'utf8')), false);
  } finally {
    for (const run of runs) endRun(run);
    process.env.PATH = oldPath;
    if (oldLog === undefined) delete process.env.RK_TEST_UNIT_LOG; else process.env.RK_TEST_UNIT_LOG = oldLog;
    if (oldScratch === undefined) delete process.env.RK_TEST_UNIT_SCRATCH; else process.env.RK_TEST_UNIT_SCRATCH = oldScratch;
    if (oldNonce === undefined) delete process.env.RK_TEST_UNIT_NONCE; else process.env.RK_TEST_UNIT_NONCE = oldNonce;
    if (oldTgz === undefined) delete process.env.RK_TEST_UNIT_TGZ; else process.env.RK_TEST_UNIT_TGZ = oldTgz;
  }
});

test('Windows qualification verifies package, exports durable bytes and evidence, and uploads nothing', async () => {
  const root = workspace({ kind: 'cargo' });
  const h = harness(root, 'cargo', { platform: 'win32', arch: 'x64' });
  const bundle = path.join(root, 'qualified');
  const argv = ['--local', '--crate', 'rightkit-demo', '--workspace', root, '--qualify-only', '--bundle', bundle];
  const result = await runLocalPublish('cargo', argv, h.deps);
  assert.equal(result.qualifiedOnly, true);
  assert.equal(fs.readFileSync(result.artifactFile, 'utf8'), 'crate-bytes');
  const evidence = JSON.parse(fs.readFileSync(result.evidencePath, 'utf8'));
  assert.equal(evidence.hostPolicy, 'win32-only');
  assert.equal(evidence.runs[0].host.os, 'win32');
  assert.ok(evidence.runs[0].steps.some((step) => step.ok && step.command === 'cargo package --locked -p rightkit-demo'));
  assert.ok(h.calls.some(({ args }) => args.join(' ') === 'package --locked -p rightkit-demo'));
  assert.equal(h.published.length, 0);
  const commandCount = h.calls.length;
  await refused(runLocalPublish('cargo', argv, h.deps), /bundle already exists/);
  assert.equal(h.calls.length, commandCount);
});

test('single-crate qualify-only with --jobs: cargo gets --jobs after the subcommand, evidence records jobs, recorded steps stay canonical', async () => {
  const root = workspace({ kind: 'cargo' });
  const h = harness(root, 'cargo', { platform: 'win32', arch: 'x64' });
  const bundle = path.join(root, 'qualified');
  const result = await runLocalPublish('cargo', ['--local', '--crate', 'rightkit-demo', '--workspace', root, '--qualify-only', '--bundle', bundle, '--jobs', '3'], h.deps);
  for (const sub of ['test', 'clippy', 'check', 'package']) {
    const calls = h.calls.filter(({ command, args }) => command === 'cargo' && args[0] === sub);
    assert.ok(calls.length > 0, sub);
    for (const { args } of calls) {
      const at = args.indexOf('--jobs'); const separator = args.indexOf('--');
      assert.ok(at > 0 && args.lastIndexOf('--jobs') === at && (separator < 0 || at < separator), args.join(' '));
      assert.equal(args[at + 1], '3');
    }
  }
  for (const sub of ['fmt', 'metadata']) for (const { args } of h.calls.filter(({ command, args: a }) => command === 'cargo' && a[0] === sub)) assert.equal(args.includes('--jobs'), false);
  const evidence = JSON.parse(fs.readFileSync(result.evidencePath, 'utf8'));
  assert.equal(evidence.runs[0].jobs, 3);
  assert.ok(evidence.runs[0].steps.every((step) => !step.command.includes('--jobs')));
  assert.ok(evidence.runs[0].steps.some((step) => step.command === 'cargo package --locked -p rightkit-demo'));
  assert.equal(provenGateSteps(evidence).tests, true);
  assert.equal(provenGateSteps(evidence).clippy, true);
  const bad = structuredClone(evidence); bad.runs[0].jobs = 99;
  const gate = checkPublicationGate({ kind: 'cargo', name: 'rightkit-demo', version: '1.2.3', packagePath: root, evidencePath: 'x', git: (args) => (args[0] === 'rev-parse' ? HEAD : ''), readFile: () => JSON.stringify(bad) });
  assert.ok(gate.missing.some((line) => /jobs \(must be an integer from 1 to 64\)/.test(line)));
});


test('jobs bounds preserve qualification-only scope', () => {
  const argv = ['--local', '--crate', 'rightkit-demo', '--qualify-only', '--bundle', 'out'];
  for (const bad of ['0', '-1', '65', '2.5', 'x', '', '1e1']) assert.throws(() => parseLocalPublishArgs('cargo', [...argv, '--jobs', bad]), /--jobs must be/);
  assert.throws(() => parseLocalPublishArgs('cargo', ['--local', '--crate', 'rightkit-demo', '--jobs', '4']), /--jobs requires --qualify-only/);
  assert.equal(parseLocalPublishArgs('cargo', [...argv, '--jobs', '12']).jobs, 12);
});

test('on a managed host every pnpm step is its rightkit-pnpm broker job, matching the stage commands the receipts are checked against', async () => {
  const { buildLaunch } = await import('./build-launch.mjs');
  const { expectedStageCommands, requestIs } = await import('./stage-commands.mjs');
  const root = path.resolve(import.meta.dirname, '..', '..');
  const config = JSON.parse(fs.readFileSync(path.join(root, 'ci', 'gate.config.json'), 'utf8'));
  const manifest = JSON.parse(fs.readFileSync(path.join(import.meta.dirname, 'package.json'), 'utf8'));
  const rows = expectedStageCommands({ kind: 'npm', unit: '@rightkit/release', config, manifest, platform: 'darwin' });
  const managed = { env: { PATH: '/managed/agent-bin' }, platform: 'darwin', exists: (p) => p === '/managed/agent-bin/rustright', which: (c) => (c === 'rustright' ? ['/managed/agent-bin/rustright'] : []) };
  const compileSteps = [npmBuildClosureArgs('@rightkit/release'), ['--dir', 'packages/release', 'run', 'test']];
  // @rightkit/release ships the signed swap helper, written into its own directory of the snapshot, so it packs from there: a RELATIVE --dir.
  const packStep = ['--dir', 'packages/release', 'pack', '--pack-destination', '/Volumes/D/scratch/rk-local-publish-x/pack'];
  for (const [stage, steps] of [['compile', compileSteps], ['package', [packStep]]]) {
    for (const [i, args] of steps.entries()) {
      const target = buildLaunch('pnpm', args, managed);
      assert.equal(target.command, '/managed/agent-bin/rustright');
      assert.deepEqual(target.args, ['run', 'rightkit-pnpm', '--', ...args]);
      // The broker records the adapter's argv after `--` as requestedArgv: the receipt of this job satisfies the stage's row.
      const pnpmRows = rows[stage].filter((row) => row.kind === 'adapter');
      assert.ok(requestIs({ request: { kind: 'adapter', adapter: 'rightkit-pnpm', requestedArgv: target.args.slice(3) } }, pnpmRows[i]), `${stage} ${args.join(' ')}`);
    }
  }
});
