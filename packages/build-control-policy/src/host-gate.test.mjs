import { test } from 'node:test';
import assert from 'node:assert/strict';
import { hostGateFallback } from './host-gate.mjs';

// The host config pin went in 7065ef9be: a Mac or Windows host runs a sealed install, and hostGateFallback is what runs without one.
test('without a sealed install, Mac, Windows and unknown hosts are refused', () => {
  for (const platform of ['darwin', 'win32']) assert.throws(() => hostGateFallback({ platform }), /no sealed gate is installed/, platform);
  assert.throws(() => hostGateFallback({ platform: 'freebsd' }), /managed Mac and Windows hosts and on Linux only/);
});

test('linux runs the checkout\'s lockfile-pinned gate directly, with no sealed install', () => {
  const lock = "importers:\n  .:\n    devDependencies:\n      '@rightkit/release':\n        specifier: 0.6.16\n        version: 0.6.16\n";
  const files = { '/repo/pnpm-lock.yaml': lock, '/store/@rightkit/release/package.json': JSON.stringify({ version: '0.6.16' }) };
  const read = (p) => { if (!(p in files)) throw new Error(`ENOENT ${p}`); return files[p]; };
  const realpath = (p) => p === '/repo/node_modules/@rightkit/release/bin/rightkit-gate.mjs' ? '/store/@rightkit/release/bin/rightkit-gate.mjs' : (() => { throw new Error('ENOENT'); })();
  const gitTop = () => '/repo';
  assert.equal(hostGateFallback({ platform: 'linux', read, realpath, gitTop }), '/store/@rightkit/release/bin/rightkit-gate.mjs');
  files['/store/@rightkit/release/package.json'] = JSON.stringify({ version: '0.6.15' });
  assert.throws(() => hostGateFallback({ platform: 'linux', read, realpath, gitTop }), /not the locked 0.6.16/);
  assert.throws(() => hostGateFallback({ platform: 'linux', read, realpath: () => { throw new Error('x'); }, gitTop }), /pnpm install/);
  assert.throws(() => hostGateFallback({ platform: 'linux', read, realpath, gitTop: () => null }), /git checkout/);
});
