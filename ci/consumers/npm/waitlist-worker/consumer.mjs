import { validateInstalledArtifact } from './provenance.mjs';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';

const recipeId = 'waitlist-worker-root-export-consumer';
const result = { recipeId, schemaVersion: 1, ok: false, host: { platform: process.platform, arch: process.arch, node: process.version }, artifact: null, scenarios: [], errors: [], nativeHostQualified: false };
const failure = error => ({ name: error?.name ?? 'Error', message: String(error?.message ?? error) });
const required = name => { assert(process.env[name], `${name} is required`); return process.env[name]; };
const surface = [".", "./cors", "./rate-limit", "./update-feed"];
const expected = ["createWaitlistWorker", "isValidEmail", "isOriginAllowed", "hashIp"];
const store = () => { const map = new Map(); return { map, get: async key => map.get(key) ?? null, put: async (key, value) => { map.set(key, value); } }; };
const broken = { get: async () => { throw new Error('store down'); }, put: async () => { throw new Error('store down'); } };

try {
  const archive = path.resolve(required('RIGHTKIT_CONSUMER_ARTIFACT'));
  const sha256 = required('RIGHTKIT_CONSUMER_ARTIFACT_SHA256');
  const version = required('RIGHTKIT_CONSUMER_EXPECTED_VERSION');
  const resolution = required('RIGHTKIT_CONSUMER_RESOLUTION');
  assert(['packed', 'fetched'].includes(resolution));
  assert.match(sha256, /^[a-f0-9]{64}$/);
  assert.equal(createHash('sha256').update(readFileSync(archive)).digest('hex'), sha256);
  const root = import.meta.resolve('@rightkit/waitlist-worker');
  const provenance = validateInstalledArtifact({ fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/waitlist-worker', rootResolvedUrl: root, entries: { '@rightkit/waitlist-worker': root } });
  result.artifact = provenance.artifact;
  const manifest = JSON.parse(readFileSync(path.join(path.dirname(provenance.artifact.modulePath), '..', 'package.json'), 'utf8'));

  async function run(name, operation) {
    const entry = { name, ok: false, evidence: null, error: null };
    result.scenarios.push(entry);
    try { entry.evidence = await operation(); entry.ok = true; }
    catch (error) { entry.error = failure(error); throw error; }
  }

  await run('root-export-resolves-and-exposes-reviewed-names', async () => {
    assert.equal(manifest.name, '@rightkit/waitlist-worker');
    assert.deepEqual(Object.keys(manifest.exports ?? {}).sort(), surface);
    const mod = await import(provenance.entries['@rightkit/waitlist-worker']);
    for (const key of expected) assert.ok(key in mod, `missing root export ${key}`);
    return { checked: expected, exportKeys: surface.length };
  });

  await run('signup-answers-and-private-rate-limit', async () => {
    const { createWaitlistWorker, hashIp } = await import(provenance.entries['@rightkit/waitlist-worker']);
    const origin = 'https://example.com', ip = '203.0.113.7';
    const worker = createWaitlistWorker({ allowedOrigins: [origin], detailFields: [{ name: 'tool', maxLength: 5 }], recordSource: false, rateLimitPerHour: 7 });
    const env = { WAITLIST: store(), RATELIMIT: store() };
    const send = async (body, over = env, method = 'POST') => {
      const init = { method, headers: { Origin: origin, 'CF-Connecting-IP': ip } };
      if (method === 'POST') init.body = body;
      const response = await worker.fetch(new Request('https://api.example.com/waitlist', init), over, { waitUntil() {} });
      assert.equal(response.headers.get('Access-Control-Allow-Origin'), origin);
      return [response.status, await response.json()];
    };
    const signup = JSON.stringify({ email: ' User@Example.com ' });
    assert.deepEqual(await send(signup), [200, { ok: true }]);
    assert.deepEqual(await send(signup), [200, { ok: true, already_subscribed: true }]);
    assert.deepEqual(await send(JSON.stringify({ email: 'user@example.com', tool: 'browser' })), [200, { ok: true, already_subscribed: true, updated: true }]);
    assert.deepEqual(await send(JSON.stringify({ email: 'nope' })), [400, { error: 'invalid_email' }]);
    assert.deepEqual(await send('{'), [400, { error: 'invalid_json' }]);
    assert.deepEqual(await send('null'), [400, { error: 'invalid_json' }]);
    assert.deepEqual(await send('3'), [400, { error: 'invalid_json' }]);
    assert.deepEqual(await send(signup), [429, { error: 'rate_limited' }]);
    assert.deepEqual(await send(undefined, env, 'GET'), [405, { error: 'method_not_allowed' }]);
    const hash = await hashIp(ip);
    assert.deepEqual([...env.RATELIMIT.map.keys()], [`rate:waitlist:${createHash('sha256').update(hash).digest('hex')}`]);
    const record = JSON.parse(env.WAITLIST.map.get('user@example.com'));
    assert.equal(record.ip_hash, hash);
    assert.equal(record.tool, 'brows');
    assert.ok(!('source' in record));
    assert.ok(![...env.RATELIMIT.map, ...env.WAITLIST.map].flat().join().includes(ip));
    const soft = { WAITLIST: store(), RATELIMIT: broken };
    assert.deepEqual(await send(signup, soft), [200, { ok: true }]);
    assert.equal(soft.WAITLIST.map.size, 1);
    assert.deepEqual(await send(signup, { WAITLIST: broken }), [500, { error: 'server_error' }]);
    return { answers: 12 };
  });

  assert.equal(result.scenarios.length, 2);
  result.ok = true;
} catch (error) {
  result.errors.push(failure(error));
  process.exitCode = 1;
}
process.stdout.write(`${JSON.stringify(result)}\n`);
