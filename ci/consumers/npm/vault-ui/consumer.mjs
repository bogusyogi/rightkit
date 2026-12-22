import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { validateInstalledArtifact } from './provenance.mjs';

const recipeId = 'vault-ui-window-rules-consumer';
const result = { recipeId, schemaVersion: 1, ok: false, host: { platform: process.platform, arch: process.arch, node: process.version }, artifact: null, scenarios: [], errors: [], nativeHostQualified: false };
const failure = error => ({ name: error?.name ?? 'Error', message: String(error?.message ?? error) });
const required = name => { assert(process.env[name], `${name} is required`); return process.env[name]; };

try {
  const archive = path.resolve(required('RIGHTKIT_CONSUMER_ARTIFACT'));
  const sha256 = required('RIGHTKIT_CONSUMER_ARTIFACT_SHA256');
  const version = required('RIGHTKIT_CONSUMER_EXPECTED_VERSION');
  const resolution = required('RIGHTKIT_CONSUMER_RESOLUTION');
  assert(['packed', 'fetched'].includes(resolution));
  assert.match(sha256, /^[a-f0-9]{64}$/);
  assert.equal(createHash('sha256').update(readFileSync(archive)).digest('hex'), sha256);
  const root = import.meta.resolve('@rightkit/vault-ui');
  const provenance = validateInstalledArtifact({ fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/vault-ui', rootResolvedUrl: root, entries: { '@rightkit/vault-ui': root } });
  result.artifact = provenance.artifact;
  const unit = await import(provenance.entries['@rightkit/vault-ui']);

  async function run(name, operation) {
    const entry = { name, ok: false, evidence: null, error: null };
    result.scenarios.push(entry);
    try { entry.evidence = await operation(); entry.ok = true; }
    catch (error) { entry.error = failure(error); throw error; }
  }

  await run('an engine refusal keeps its code', async () => {
    const call = unit.createEngineCall(async () => { throw { code: 'locked', message: 'The vault is locked.' }; });
    await assert.rejects(call('vault.list'), error => error instanceof unit.EngineError && error.code === 'locked');
    return { refused: 1 };
  });
  await run('a refused join starts again', () => {
    for (const code of unit.JOIN_FATAL_CODES) assert.equal(unit.classifyPairingError(code).ends, true);
    assert.equal(unit.joinNext('request', false, 'confirmed'), undefined);
    return { codes: unit.JOIN_FATAL_CODES.length };
  });
  await run('sync severity', () => {
    assert.equal(unit.syncSeverity(undefined), 'idle');
    assert.equal(unit.syncSeverity({ state: 'halted', code: '' }), 'bad');
    return { states: 2 };
  });
  assert.equal(result.scenarios.length, 3);
  result.ok = true;
} catch (error) {
  result.errors.push(failure(error));
  process.exitCode = 1;
}
process.stdout.write(`${JSON.stringify(result)}\n`);
