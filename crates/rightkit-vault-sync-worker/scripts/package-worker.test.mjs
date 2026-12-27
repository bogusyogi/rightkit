import assert from 'node:assert/strict';
import test from 'node:test';

import { generateShim, parseArgs } from './package-worker.mjs';

test('generateShim binds fetch, scheduled, and queue handlers to env and ctx', () => {
  const input = [
    'export async function fetch(req, env, ctx) { return null; }',
    'export function scheduled(event, env, ctx) { return null; }',
    'export async function queue(batch, env, ctx) { return null; }',
    'export function ping(x) { return x; }',
  ].join('\n');

  const shim = generateShim(input);
  assert.match(shim, /import \{ WorkerEntrypoint \} from "cloudflare:workers";/);
  assert.match(shim, /Entrypoint\.prototype\.fetch = function fetch \(arg\) \{\n  return exports\.fetch\.call\(this, arg, this\.env, this\.ctx\);\n\}/);
  assert.match(shim, /Entrypoint\.prototype\.scheduled = function scheduled \(arg\) \{\n  return exports\.scheduled\.call\(this, arg, this\.env, this\.ctx\);\n\}/);
  assert.match(shim, /Entrypoint\.prototype\.queue = function queue \(arg\) \{\n  return exports\.queue\.call\(this, arg, this\.env, this\.ctx\);\n\}/);
  assert.match(shim, /Entrypoint\.prototype\.ping = exports\.ping;/);
  assert.match(shim, /export default Entrypoint;/);
});

test('generateShim routes connect and connect_udp protocols cleanly', () => {
  const both = generateShim(
    'export function connect(sock, env, ctx) {}\nexport function connect_udp(sock, env, ctx) {}\n',
  );
  assert.match(both, /if \(arg\.protocol === "udp"\)/);
  assert.match(both, /return exports\.connect_udp\.call\(this, arg, this\.env, this\.ctx\);/);
  assert.match(both, /return exports\.connect\.call\(this, arg, this\.env, this\.ctx\);/);
  assert.doesNotMatch(both, /No UDP connect handler/);
  assert.doesNotMatch(both, /No TCP connect handler/);

  const tcpOnly = generateShim('export function connect(sock, env, ctx) {}\n');
  assert.match(tcpOnly, /throw new TypeError\("No UDP connect handler is defined"\);/);
  assert.match(tcpOnly, /return exports\.connect\.call\(this, arg, this\.env, this\.ctx\);/);

  const udpOnly = generateShim('export function connect_udp(sock, env, ctx) {}\n');
  assert.match(udpOnly, /return exports\.connect_udp\.call\(this, arg, this\.env, this\.ctx\);/);
  assert.match(udpOnly, /throw new TypeError\("No TCP connect handler is defined"\);/);
});

test('generateShim re-exports Durable Object classes and aliased handlers', () => {
  const input = [
    'export { _fetch as fetch, _scheduled as scheduled };',
    'export class RelayRoom {}',
    'export class VaultCoordinator {}',
  ].join('\n');

  const shim = generateShim(input);
  assert.match(shim, /Entrypoint\.prototype\.fetch = function fetch \(arg\)/);
  assert.match(shim, /Entrypoint\.prototype\.scheduled = function scheduled \(arg\)/);
  assert.match(shim, /export const RelayRoom = exports\.RelayRoom;/);
  assert.match(shim, /export const VaultCoordinator = exports\.VaultCoordinator;/);
});

test('parseArgs parses key-value and boolean CLI flags', () => {
  assert.deepEqual(
    parseArgs(['--wasm', 'a.wasm', '--out', 'dist', '--expected-version', '0.2.131', '--flag']),
    {
      wasm: 'a.wasm',
      out: 'dist',
      'expected-version': '0.2.131',
      flag: true,
    },
  );
});
