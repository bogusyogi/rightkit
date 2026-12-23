import { validateInstalledArtifact } from './provenance.mjs';
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { createHash } from 'node:crypto';
import { mkdtempSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const recipeId = 'agent-rpc-client-stdio-session-consumer';
const result = {
  schemaVersion: 1, recipeId, ok: false, nativeHostQualified: false,
  host: { platform: process.platform, arch: process.arch, node: process.version },
  artifact: null, scenarios: [], errors: [],
};
const required = name => { assert(process.env[name], `${name} is required`); return process.env[name]; };

// The stand-in agent. The client starts `<binary> rpc ...`, so the binary is Node and this file is named `rpc` in
// the working directory. It speaks JSON-RPC 2.0, one record per line, and adds the noise a real agent may print.
const AGENT = String.raw`
const readline = require('node:readline');
const send = record => process.stdout.write(JSON.stringify(record) + '\n');
let waiting = null;
let first = true;
readline.createInterface({ input: process.stdin }).on('line', line => {
  const request = JSON.parse(line);
  const reply = result => send({ jsonrpc: '2.0', id: request.id, result });
  if (first) {
    first = false;
    process.stdout.write('\nnot json at all\n');
    send({ jsonrpc: '2.0', id: 987654, result: 'nobody asked' });
    send({ jsonrpc: '2.0', method: 'something/unknown', params: {} });
  }
  switch (request.method) {
    case 'initialize': return reply({ capabilities: request.params.capabilities, argv: process.argv.slice(2) });
    case 'ping': return reply('pong');
    case 'abort': return reply({ aborted: true, hasParams: 'params' in request });
    case 'shutdown': reply({}); return process.exit(0);
    case 'approval/respond': {
      reply({});
      const done = waiting; waiting = null;
      return done(request.params);
    }
    case 'prompt': {
      const text = request.params.text;
      if (text === 'event') { send({ jsonrpc: '2.0', method: 'event', params: { kind: 'text', text: 'hi' } }); send({ jsonrpc: '2.0', method: 'event' }); return reply({ done: true }); }
      if (text === 'fail') return send({ jsonrpc: '2.0', id: request.id, error: { code: -32001, message: 'refused' } });
      if (text === 'expire') { send({ jsonrpc: '2.0', method: 'approval/expired', params: { toolCallId: 't9' } }); return reply({ done: true }); }
      if (text === 'die') return process.exit(3);
      if (text === 'hang') return undefined;
      if (text === 'approve') {
        waiting = answer => reply({ answer });
        return send({ jsonrpc: '2.0', method: 'approval/request', params: { toolCallId: 't1', tool: 'write_file' } });
      }
      return reply({ echoed: text });
    }
    default: return send({ jsonrpc: '2.0', id: request.id, error: { code: -32601, message: 'method not found' } });
  }
});
`;

// Fixture failures report fixed scenario names only: never serialize an untrusted module error.
let stage = 'artifact-provenance';
let scratch = null;
try {
  const archive = required('RIGHTKIT_CONSUMER_ARTIFACT');
  assert(archive.startsWith('/') || /^[A-Za-z]:[\\/]/.test(archive), 'artifact must be absolute');
  const sha256 = required('RIGHTKIT_CONSUMER_ARTIFACT_SHA256');
  const version = required('RIGHTKIT_CONSUMER_EXPECTED_VERSION');
  const resolution = required('RIGHTKIT_CONSUMER_RESOLUTION');
  assert.equal(createHash('sha256').update(readFileSync(archive)).digest('hex'), sha256);
  const root = import.meta.resolve('@rightkit/agent-rpc-client');
  const provenance = validateInstalledArtifact({
    fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/agent-rpc-client', rootResolvedUrl: root,
    entries: { '@rightkit/agent-rpc-client': root },
  });
  result.artifact = provenance.artifact;
  const client = await import(provenance.entries['@rightkit/agent-rpc-client']);
  const { AgentRpc, AgentRpcError } = client;
  const packageRoot = realpathSync(path.resolve(path.dirname(realpathSync(fileURLToPath(root))), '..'));
  const installed = JSON.parse(readFileSync(path.join(packageRoot, 'package.json'), 'utf8'));
  const run = async (name, body) => { stage = name; const evidence = await body(); result.scenarios.push({ name, ok: true, evidence }); };

  scratch = mkdtempSync(path.join(os.tmpdir(), 'rk-agent-rpc-consumer-'));
  writeFileSync(path.join(scratch, 'rpc'), AGENT);
  const open = (options = {}) => new AgentRpc({ binary: process.execPath, cwd: scratch, ...options });
  const rejection = async promise => { try { await promise; } catch (error) { return error; } assert.fail('expected a rejection'); };

  await run('installed-manifest-and-exact-export-surface', async () => {
    assert.equal(installed.name, '@rightkit/agent-rpc-client');
    assert.equal(installed.version, version);
    assert.equal(installed.type, 'module');
    assert.deepEqual(installed.exports, { '.': { types: './src/index.d.ts', import: './src/index.mjs' }, './python': './python/agent_rpc.py' });
    for (const field of ['dependencies', 'optionalDependencies', 'peerDependencies', 'bin']) assert.equal(installed[field], undefined);
    assert.deepEqual(Object.keys(client).sort(), ['AgentRpc', 'AgentRpcError']);
    assert.ok(readFileSync(path.join(packageRoot, 'python', 'agent_rpc.py'), 'utf8').includes('class AgentRpc'));
    assert.ok(readFileSync(path.join(packageRoot, 'src', 'index.d.ts'), 'utf8').includes('AgentRpc'));
    return { exports: ['.', './python'], dependencies: 0, moduleExports: 2 };
  });

  await run('constructor-argv-and-initialize', async () => {
    assert.throws(() => new AgentRpc(), TypeError);
    assert.throws(() => new AgentRpc({ args: ['x'] }), /needs the path or name of the binary/);
    const plain = open();
    const first = await plain.initialize();
    assert.deepEqual(first, { capabilities: { approvals: true }, argv: [] }, 'noise before the first answer is ignored');
    assert.equal(await plain.close(), 0);
    // The approval timeout comes right after `rpc`, before the caller's own arguments.
    const flagged = open({ approvals: false, approvalTimeoutSecs: 45, args: ['--model', 'm1'] });
    assert.deepEqual(await flagged.initialize(), { capabilities: { approvals: false }, argv: ['--approval-timeout-secs', '45', '--model', 'm1'] });
    assert.equal(await flagged.close(), 0);
    return { refusedWithoutBinary: 2, noiseIgnored: true, argvOrder: true };
  });

  await run('requests-answers-and-typed-errors', async () => {
    const agent = open();
    assert.equal(await agent.ping(), 'pong');
    assert.deepEqual(await agent.prompt('hello'), { echoed: 'hello' });
    assert.deepEqual(await agent.abort(), { aborted: true, hasParams: false }, 'a request without params sends no params field');
    // Answers are matched by id, not by order.
    const [a, b, c] = await Promise.all([agent.prompt('one'), agent.ping(), agent.prompt('two')]);
    assert.deepEqual([a, b, c], [{ echoed: 'one' }, 'pong', { echoed: 'two' }]);
    const refused = await rejection(agent.prompt('fail'));
    assert.ok(refused instanceof AgentRpcError && refused instanceof Error);
    assert.deepEqual([refused.name, refused.code, refused.rpcMessage, refused.message], ['AgentRpcError', -32001, 'refused', '-32001: refused']);
    const unknown = await rejection(agent.request('no/such-method', { a: 1 }));
    assert.equal(unknown.code, -32601);
    assert.equal(await agent.ping(), 'pong', 'the session survives an error answer');
    assert.equal(await agent.close(), 0);
    return { methods: 5, concurrent: 3, typedErrors: 2 };
  });

  await run('events-and-approval-expiry', async () => {
    const agent = open();
    const events = [];
    const expired = [];
    agent.on('event', params => events.push(params));
    agent.on('approval-expired', params => expired.push(params));
    assert.deepEqual(await agent.prompt('event'), { done: true });
    assert.deepEqual(events, [{ kind: 'text', text: 'hi' }, {}], 'a notification without params is delivered as an empty object');
    assert.deepEqual(await agent.prompt('expire'), { done: true });
    assert.deepEqual(expired, [{ toolCallId: 't9' }]);
    assert.equal(await agent.close(), 0);
    return { events: 2, expired: 1 };
  });

  await run('approval-decisions', async () => {
    const ask = async (onApproval) => {
      const agent = open(onApproval === undefined ? {} : { onApproval });
      const requests = [];
      agent.on('approval-request', params => requests.push(params));
      const answered = await agent.prompt('approve');
      assert.deepEqual(requests, [{ toolCallId: 't1', tool: 'write_file' }]);
      assert.equal(await agent.close(), 0);
      return answered.answer;
    };
    assert.deepEqual(await ask(undefined), { toolCallId: 't1', approved: false }, 'no handler means no');
    assert.deepEqual(await ask(() => true), { toolCallId: 't1', approved: true });
    assert.deepEqual(await ask(async () => false), { toolCallId: 't1', approved: false });
    assert.deepEqual(await ask(() => ({ approved: true, remember: 'session' })), { toolCallId: 't1', approved: true, remember: 'session' });
    assert.deepEqual(await ask(() => ({ approved: true, remember: 'project' })), { toolCallId: 't1', approved: true, remember: 'project' });
    assert.deepEqual(await ask(() => ({ approved: true, remember: 'forever' })), { toolCallId: 't1', approved: true }, 'an unknown remember value is dropped');
    assert.deepEqual(await ask(() => ({ approved: false, remember: 'session' })), { toolCallId: 't1', approved: false }, 'a refusal is never remembered');
    assert.deepEqual(await ask(() => { throw new Error('handler broke'); }), { toolCallId: 't1', approved: false }, 'a throwing handler means no');
    assert.deepEqual(await ask(() => null), { toolCallId: 't1', approved: false });
    let seen = null;
    await ask(request => { seen = request; return false; });
    assert.deepEqual(seen, { toolCallId: 't1', tool: 'write_file' });
    return { decisions: 9, handlerSawRequest: true };
  });

  await run('process-exit-fails-pending-and-later-requests', async () => {
    const agent = open({ name: 'testagent' });
    assert.equal(await agent.ping(), 'pong');
    const hanging = rejection(agent.prompt('hang'));
    const dying = rejection(agent.prompt('die'));
    for (const error of [await hanging, await dying]) {
      assert.ok(error instanceof AgentRpcError);
      assert.deepEqual([error.code, error.rpcMessage], [-32000, 'the testagent rpc process exited']);
    }
    const late = await rejection(agent.ping());
    assert.deepEqual([late.code, late.rpcMessage], [-32000, 'the testagent rpc process exited']);
    assert.equal(await agent.close(), 3, 'close reports the exit code and does not send shutdown to a dead process');
    assert.equal(await agent.close(), 3);
    return { pendingFailed: 2, lateRefused: true, exitCode: 3 };
  });

  await run('binary-that-cannot-start', async () => {
    const agent = new AgentRpc({ binary: path.join(scratch, 'no-such-binary'), name: 'ghost' });
    const failed = await rejection(agent.initialize());
    assert.ok(failed instanceof AgentRpcError);
    assert.ok([-32603, -32000].includes(failed.code));
    assert.match(failed.rpcMessage, /ghost/);
    assert.equal(await agent.close(), 1);
    const after = await rejection(agent.ping());
    assert.deepEqual([after.code, after.rpcMessage], [-32000, 'the ghost rpc process exited']);
    return { startFailureTyped: true, closeCode: 1 };
  });

  stage = 'qualification-complete';
  result.ok = true;
} catch {
  result.errors.push({ stage, code: 'consumer-assertion-failed' });
  process.exitCode = 1;
} finally {
  if (scratch) rmSync(scratch, { recursive: true, force: true });
}
process.stdout.write(`${JSON.stringify(result)}\n`);
