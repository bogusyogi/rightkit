import { validateInstalledArtifact } from './provenance.mjs';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';

const recipeId = 'agent-ui-approvals-root-export-consumer';
const result = { recipeId, schemaVersion: 1, ok: false, host: { platform: process.platform, arch: process.arch, node: process.version }, artifact: null, scenarios: [], errors: [], nativeHostQualified: false };
const failure = error => ({ name: error?.name ?? 'Error', message: String(error?.message ?? error) });
const required = name => { assert(process.env[name], `${name} is required`); return process.env[name]; };
const surface = [".", "./package.json"];
const expected = ["setHostAppName", "hostAppName", "useAgentApprovals", "approvalThreadModel", "agentAuditEntry","agentScopes", "auditScope", "useApprovalCardModel", "useAgentsSettingsModel"];

try {
  const archive = path.resolve(required('RIGHTKIT_CONSUMER_ARTIFACT'));
  const sha256 = required('RIGHTKIT_CONSUMER_ARTIFACT_SHA256');
  const version = required('RIGHTKIT_CONSUMER_EXPECTED_VERSION');
  const resolution = required('RIGHTKIT_CONSUMER_RESOLUTION');
  assert(['packed', 'fetched'].includes(resolution));
  assert.match(sha256, /^[a-f0-9]{64}$/);
  assert.equal(createHash('sha256').update(readFileSync(archive)).digest('hex'), sha256);
  const root = import.meta.resolve('@rightkit/agent-ui-approvals');
  const provenance = validateInstalledArtifact({ fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/agent-ui-approvals', rootResolvedUrl: root, entries: { '@rightkit/agent-ui-approvals': root } });
  result.artifact = provenance.artifact;
  const manifest = JSON.parse(readFileSync(path.join(path.dirname(provenance.artifact.modulePath), '..', 'package.json'), 'utf8'));

  async function run(name, operation) {
    const entry = { name, ok: false, evidence: null, error: null };
    result.scenarios.push(entry);
    try { entry.evidence = await operation(); entry.ok = true; }
    catch (error) { entry.error = failure(error); throw error; }
  }

  await run('root-export-resolves-and-exposes-reviewed-names', async () => {
    assert.equal(manifest.name, '@rightkit/agent-ui-approvals');
    assert.deepEqual(Object.keys(manifest.exports ?? {}).sort(), surface);
    const mod = await import(provenance.entries['@rightkit/agent-ui-approvals']);
    for (const key of expected) assert.ok(key in mod, `missing root export ${key}`);
    for (const gone of ['AgentApprovalCard', 'SettingsAgentsSection']) assert.ok(!(gone in mod), `${gone} is an app screen`);
    // Both agent wires: gateway 0.3.0 (scopes/scope) and older (accounts/account_id).
    assert.deepEqual(mod.agentScopes({ scopes: ['me@example.com'] }), ['me@example.com']);
    assert.deepEqual(mod.agentScopes({ accounts: ['me@example.com'] }), ['me@example.com']);
    assert.deepEqual(mod.agentScopes({}), []);
    assert.equal(mod.auditScope({ scope: 'me@example.com' }), 'me@example.com');
    assert.equal(mod.auditScope({ account_id: 'me@example.com' }), 'me@example.com');
    assert.equal(mod.auditScope({}), null);
    return { checked: expected, exportKeys: surface.length, wires: 2 };
  });

  assert.equal(result.scenarios.length, 1);
  result.ok = true;
} catch (error) {
  result.errors.push(failure(error));
  process.exitCode = 1;
}
process.stdout.write(`${JSON.stringify(result)}\n`);
