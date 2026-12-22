import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { validateInstalledArtifact } from './provenance.mjs';

const recipeId = 'vault-extension-core-rules-consumer';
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
  const root = import.meta.resolve('@rightkit/vault-extension-core');
  const provenance = validateInstalledArtifact({ fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/vault-extension-core', rootResolvedUrl: root, entries: { '@rightkit/vault-extension-core': root } });
  result.artifact = provenance.artifact;
  const unit = await import(provenance.entries['@rightkit/vault-extension-core']);

  async function run(name, operation) {
    const entry = { name, ok: false, evidence: null, error: null };
    result.scenarios.push(entry);
    try { entry.evidence = await operation(); entry.ok = true; }
    catch (error) { entry.error = failure(error); throw error; }
  }

  await run('password rules of a site', () => {
    const plain = unit.policyFor({ minlength: null, maxlength: null, passwordrules: null });
    assert.equal(plain.ok, true);
    assert.equal(plain.policy.min_length, unit.DEFAULT_MIN_LENGTH);
    const ruled = unit.policyFor({ minlength: 8, maxlength: 20, passwordrules: 'required: lower; required: digit; allowed: [-_];' });
    assert.equal(ruled.ok, true);
    assert.equal(ruled.policy.max_length, 20);
    assert.equal(ruled.policy.require_upper, false);
    assert.equal([...ruled.policy.allowed_symbols].sort().join(''), '-_');
    assert.equal(unit.policyFor({ minlength: 30, maxlength: 8, passwordrules: null }).ok, false);
    return { min: plain.policy.min_length };
  });
  await run('account choice never guesses', () => {
    const offered = ['1', '2'].map(id => ({ id, title: `Made up ${id}`, username: 'ada' }));
    assert.equal(unit.chooseAccounts('ada', offered).only, null);
    assert.equal(unit.chooseAccounts('ada', offered.slice(0, 1)).only.id, '1');
    assert.equal(unit.chooseAccounts('ada', Array.from({ length: 201 }, () => offered[0])).refused, 'too_many');
    return { offered: offered.length };
  });
  await run('lock state fails closed', () => {
    const open = unit.next(unit.INITIAL, { type: 'reply', raw: { locked: false, agent_sessions: 0, epoch: 1 }, at: 10 });
    assert.equal(open.kind, 'open');
    assert.equal(unit.next(open, { type: 'host_lost' }).kind, 'unconfirmed');
    assert.equal(unit.parseReply({ locked: false, agent_sessions: 1, epoch: 1 }).ok, false);
    return { state: open.kind };
  });
  await run('capture limits', () => {
    assert.equal(unit.validCaptureFields('ada', 'made-up-password'), true);
    assert.equal(unit.validCaptureFields('ada', ''), false);
    assert.equal(unit.validCaptureFields('ada', 'x'.repeat(unit.MAX_PASSWORD_BYTES + 1)), false);
    return { refused: 2 };
  });

  assert.equal(result.scenarios.length, 4);
  result.ok = true;
} catch (error) {
  result.errors.push(failure(error));
  process.exitCode = 1;
}
process.stdout.write(`${JSON.stringify(result)}\n`);
