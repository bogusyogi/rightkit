import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { AgentRpc, AgentRpcError } from '../src/index.mjs';

const AGENT_SCRIPT = String.raw`
const readline = require('node:readline');
const mode = process.argv[2] || 'normal';
const send = record => process.stdout.write(JSON.stringify(record) + '\n');
readline.createInterface({ input: process.stdin }).on('line', line => {
  const req = JSON.parse(line);
  if (req.method === 'ping') {
    send({ jsonrpc: '2.0', id: req.id, result: 'pong' });
    return;
  }
  if (req.method === 'prompt' && req.params?.text === 'hang') {
    return;
  }
  if (req.method === 'shutdown') {
    if (mode === 'hang-shutdown') return;
    if (mode === 'reply-then-hang') {
      send({ jsonrpc: '2.0', id: req.id, result: { exitCode: 0 } });
      setInterval(() => {}, 60_000);
      return;
    }
    send({ jsonrpc: '2.0', id: req.id, result: { exitCode: 0 } });
    process.exit(0);
  }
});
`;

function withScratchAgent(fn) {
  const dir = mkdtempSync(path.join(os.tmpdir(), 'rk-agent-rpc-test-'));
  writeFileSync(path.join(dir, 'rpc'), AGENT_SCRIPT);
  return Promise.resolve()
    .then(() => fn(dir))
    .finally(() => rmSync(dir, { recursive: true, force: true }));
}

test('close bounds unresponsive shutdown under one deadline and settles pending requests', async () => {
  await withScratchAgent(async (dir) => {
    const rpc = new AgentRpc({ binary: process.execPath, cwd: dir, args: ['hang-shutdown'], name: 'stuck' });
    assert.equal(await rpc.ping(), 'pong');

    const pendingPrompt = rpc.prompt('hang').then(
      () => assert.fail('pending prompt should reject on forced shutdown'),
      (err) => err,
    );
    const shutdownFailures = [];
    rpc.on('shutdown-failed', (err) => shutdownFailures.push(err));

    const start = Date.now();
    const exitCode = await rpc.close({ timeoutMs: 250 });
    const elapsed = Date.now() - start;

    assert.ok(elapsed < 3000, `expected bounded shutdown, took ${elapsed}ms`);
    assert.equal(rpc.exited, true);
    assert.notEqual(exitCode, 0);

    const promptErr = await pendingPrompt;
    assert.ok(promptErr instanceof AgentRpcError);
    assert.equal(promptErr.code, -32001);
    assert.equal(shutdownFailures.length, 1);
    assert.equal(shutdownFailures[0].code, -32001);
    assert.equal(rpc.pending.size, 0);
  });
});

test('close kills a child that replies to shutdown but never exits under the same deadline', async () => {
  await withScratchAgent(async (dir) => {
    const rpc = new AgentRpc({ binary: process.execPath, cwd: dir, args: ['reply-then-hang'] });
    assert.equal(await rpc.ping(), 'pong');

    const start = Date.now();
    await rpc.close({ timeoutMs: 250 });
    const elapsed = Date.now() - start;

    assert.ok(elapsed < 3000, `expected bounded shutdown, took ${elapsed}ms`);
    assert.equal(rpc.exited, true);
  });
});

test('close returns 0 cleanly for a responsive child', async () => {
  await withScratchAgent(async (dir) => {
    const rpc = new AgentRpc({ binary: process.execPath, cwd: dir, args: ['normal'] });
    assert.equal(await rpc.ping(), 'pong');
    assert.equal(await rpc.close({ timeoutMs: 2000 }), 0);
    assert.equal(await rpc.close({ timeoutMs: 2000 }), 0);
  });
});
