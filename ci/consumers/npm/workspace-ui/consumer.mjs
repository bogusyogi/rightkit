import { validateInstalledArtifact } from './provenance.mjs';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';

const recipeId = 'workspace-ui-root-export-consumer';
const result = { recipeId, schemaVersion: 1, ok: false, host: { platform: process.platform, arch: process.arch, node: process.version }, artifact: null, scenarios: [], errors: [], nativeHostQualified: false };
const failure = error => ({ name: error?.name ?? 'Error', message: String(error?.message ?? error) });
const required = name => { assert(process.env[name], `${name} is required`); return process.env[name]; };
const surface = [".", "./client", "./host", "./lib/avatar", "./lib/calendarUtils", "./models", "./package.json"];
const expected = ["buildVcf", "parseVcf", "parseContactsCsv", "WorkspaceHostProvider", "useWorkspaceHost", "useWorkspaceState", "CalendarView", "ContactsView", "DriveView", "TasksView", "MeetView", "CalendarNav", "DriveNav", "useDrive", "colorFor", "WEEKDAYS", "MISSING_WORKSPACE_HOST_PROVIDER", "useCalendarModel", "useDriveModel", "useTasksModel"];

try {
  const archive = path.resolve(required('RIGHTKIT_CONSUMER_ARTIFACT'));
  const sha256 = required('RIGHTKIT_CONSUMER_ARTIFACT_SHA256');
  const version = required('RIGHTKIT_CONSUMER_EXPECTED_VERSION');
  const resolution = required('RIGHTKIT_CONSUMER_RESOLUTION');
  assert(['packed', 'fetched'].includes(resolution));
  assert.match(sha256, /^[a-f0-9]{64}$/);
  assert.equal(createHash('sha256').update(readFileSync(archive)).digest('hex'), sha256);
  const root = import.meta.resolve('@rightkit/workspace-ui');
  const provenance = validateInstalledArtifact({ fixtureUrl: import.meta.url, archive, sha256, version, resolution, packageName: '@rightkit/workspace-ui', rootResolvedUrl: root, entries: { '@rightkit/workspace-ui': root } });
  result.artifact = provenance.artifact;
  const manifest = JSON.parse(readFileSync(path.join(path.dirname(provenance.artifact.modulePath), '..', 'package.json'), 'utf8'));

  async function run(name, operation) {
    const entry = { name, ok: false, evidence: null, error: null };
    result.scenarios.push(entry);
    try { entry.evidence = await operation(); entry.ok = true; }
    catch (error) { entry.error = failure(error); throw error; }
  }

  await run('root-export-resolves-and-exposes-reviewed-names', async () => {
    assert.equal(manifest.name, '@rightkit/workspace-ui');
    assert.deepEqual(Object.keys(manifest.exports ?? {}).sort(), surface);
    const mod = await import(provenance.entries['@rightkit/workspace-ui']);
    for (const key of expected) assert.ok(key in mod, `missing root export ${key}`);
    // The views hold no IPC: without a host they refuse to render rather than reach for a transport.
    const { createElement } = await import('react');
    const { renderToString } = await import('react-dom/server');
    // and the error names the missing provider exactly.
    assert.match(mod.MISSING_WORKSPACE_HOST_PROVIDER, /missing <WorkspaceHostProvider host=\{\.\.\.\}>/);
    assert.throws(() => renderToString(createElement(mod.TasksNav)), error => error.message === mod.MISSING_WORKSPACE_HOST_PROVIDER);
    assert.throws(() => renderToString(createElement(mod.MeetView)), error => error.message === mod.MISSING_WORKSPACE_HOST_PROVIDER);
    const avatar = await import(new URL('./lib/avatar.js', provenance.entries['@rightkit/workspace-ui']).href);
    assert.equal(avatar.colorFor('ada@example.com'), mod.colorFor('ada@example.com'));
    assert.equal(avatar.initialOf(' ada'), 'A');
    return { checked: expected, exportKeys: surface.length };
  });

  assert.equal(result.scenarios.length, 1);
  result.ok = true;
} catch (error) {
  result.errors.push(failure(error));
  process.exitCode = 1;
}
process.stdout.write(`${JSON.stringify(result)}\n`);
