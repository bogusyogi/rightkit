import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { validateInstalledArtifact } from './provenance.mjs';

const recipeId = 'vault-web-store-and-limits-consumer';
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
  const root = import.meta.resolve('@rightkit/vault-web');
  const provenance = validateInstalledArtifact({ fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/vault-web', rootResolvedUrl: root, entries: { '@rightkit/vault-web': root } });
  result.artifact = provenance.artifact;
  const unit = await import(provenance.entries['@rightkit/vault-web']);

  async function run(name, operation) {
    const entry = { name, ok: false, evidence: null, error: null };
    result.scenarios.push(entry);
    try { entry.evidence = await operation(); entry.ok = true; }
    catch (error) { entry.error = failure(error); throw error; }
  }

  await run('item kinds and format', () => {
    assert.equal(unit.VAULT_FORMAT, 'rightkit-password-vault/2');
    assert(unit.ITEM_KINDS.includes('password') && unit.ITEM_KINDS.includes('record'));
    return { kinds: unit.ITEM_KINDS.length };
  });
  await run('key derivation limits', () => {
    unit.assertKdfSupported(unit.KDF_RECOMMENDED, 256 * 1024);
    assert.throws(() => unit.assertKdfSupported({ ...unit.KDF_RECOMMENDED, iterations: 0 }, 256 * 1024), { code: 'kdf_out_of_range' });
    assert.throws(() => unit.assertKdfSupported(unit.KDF_RECOMMENDED, 1024), { code: 'kdf_unsupported' });
    return { refused: 2 };
  });
  await run('an empty ciphertext store', async () => {
    const store = new unit.CiphertextStore(new unit.MemoryBackend());
    assert.equal(await store.readMeta(), undefined);
    return { empty: true };
  });

  assert.equal(result.scenarios.length, 3);
  result.ok = true;
} catch (error) {
  result.errors.push(failure(error));
  process.exitCode = 1;
}
process.stdout.write(`${JSON.stringify(result)}\n`);
