import { validateInstalledArtifact } from './provenance.mjs';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { entries } from './entries.mjs';
import { checkRules } from './rules.mjs';
import { moduleExports } from './exports.mjs';

const recipeId = 'agent-ui-components-root-export-consumer';
const result = { recipeId, schemaVersion: 1, ok: false, host: { platform: process.platform, arch: process.arch, node: process.version }, artifact: null, scenarios: [], errors: [], nativeHostQualified: false };
const failure = error => ({ name: error?.name ?? 'Error', message: String(error?.message ?? error) });
const required = name => { assert(process.env[name], `${name} is required`); return process.env[name]; };
const surface = Object.keys(entries).sort();
const expected = ["setHostAppName", "hostAppName", "CliSessionBrowser"];

try {
  const archive = path.resolve(required('RIGHTKIT_CONSUMER_ARTIFACT'));
  const sha256 = required('RIGHTKIT_CONSUMER_ARTIFACT_SHA256');
  const version = required('RIGHTKIT_CONSUMER_EXPECTED_VERSION');
  const resolution = required('RIGHTKIT_CONSUMER_RESOLUTION');
  assert(['packed', 'fetched'].includes(resolution));
  assert.match(sha256, /^[a-f0-9]{64}$/);
  assert.equal(createHash('sha256').update(readFileSync(archive)).digest('hex'), sha256);
  const root = import.meta.resolve('@rightkit/agent-ui-components');
  const provenance = validateInstalledArtifact({ fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/agent-ui-components', rootResolvedUrl: root, entries: { '@rightkit/agent-ui-components': root } });
  result.artifact = provenance.artifact;
  const manifest = JSON.parse(readFileSync(path.join(path.dirname(provenance.artifact.modulePath), '..', 'package.json'), 'utf8'));

  async function run(name, operation) {
    const entry = { name, ok: false, evidence: null, error: null };
    result.scenarios.push(entry);
    try { entry.evidence = await operation(); entry.ok = true; }
    catch (error) { entry.error = failure(error); throw error; }
  }

  await run('root-export-resolves-and-exposes-reviewed-names', async () => {
    assert.equal(manifest.name, '@rightkit/agent-ui-components');
    assert.deepEqual(Object.keys(manifest.exports ?? {}).sort(), surface);
    const mod = await import(provenance.entries['@rightkit/agent-ui-components']);
    for (const key of expected) assert.ok(key in mod, `missing root export ${key}`);
    return { checked: expected, exportKeys: surface.length };
  });

  await run('every-entry-point-resolves-and-exports-its-reviewed-names', async () => {
    const base = '@rightkit/agent-ui-components';
    let names = 0;
    for (const [subpath, reviewed] of Object.entries(entries)) {
      const file = fileURLToPath(import.meta.resolve(subpath === '.' ? base : base + subpath.slice(1)));
      const source = readFileSync(file, 'utf8');
      if (reviewed.file) { assert.ok(source.length > 0, `${subpath} is empty`); continue; }
      const { values, open } = moduleExports(file);
      if (open) for (const name of reviewed.values) assert.ok(values.includes(name), `${subpath} lacks ${name}`);
      else assert.deepEqual(values, reviewed.values, `${subpath} exports differ from the reviewed names`);
      const types = reviewed.types?.length ? readFileSync(file.replace(/\.js$/, '.d.ts'), 'utf8') : '';
      for (const name of reviewed.types ?? []) assert.match(types, new RegExp(`\\b${name}\\b`), `${subpath} lacks type ${name}`);
      names += reviewed.values.length + (reviewed.types?.length ?? 0);
    }
    return { entryPoints: surface.length, names };
  });

  await run('pure-rules-give-their-reviewed-results', () => checkRules(subpath => import(subpath === '.' ? '@rightkit/agent-ui-components' : '@rightkit/agent-ui-components' + subpath.slice(1))));

  assert.equal(result.scenarios.length, 3);
  result.ok = true;
} catch (error) {
  result.errors.push(failure(error));
  process.exitCode = 1;
}
process.stdout.write(`${JSON.stringify(result)}\n`);
