import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { rightkitDrift } from './rightkit-drift.mjs';
import { fileURLToPath } from 'node:url';
import { ownershipAvailability, ownershipDetection } from './ownership-availability.mjs';

const catalogUrl = new URL('./ownership-session-catalog.json', import.meta.url);
const versionsUrl = new URL('./ownership-session-versions.json', import.meta.url);
const catalog = JSON.parse(readFileSync(fileURLToPath(catalogUrl), 'utf8'));
const versions = JSON.parse(readFileSync(fileURLToPath(versionsUrl), 'utf8'));

export function renderSessionCatalog(manifest = catalog, versionManifest = versions) {
  const rows = (manifest.capabilities ?? []).map((item) => {
    const resolvedVersions = availabilityFrom(item, versionManifest);
    return `- ${item.capability} → ${item.package}: ${resolvedVersions || 'no published version recorded'}; ${ownershipDetection(item)}`;
  });
  if (manifest.internalOwners?.length) rows.push('Internal owners (not app capabilities):', ...manifest.internalOwners.map((item) => `- ${item.package}: ${item.reason}`));
  return ['RightKit ownership index (declared dependencies do not prove integration)', ...rows].join('\n');
}

export function lookupOwnership(query) {
  const term = query.trim().toLowerCase();
  if (!term) return null;
  const matches = (item) => [item.capability, item.package].some((name) => name?.toLowerCase().includes(term));
  const capabilities = catalog.capabilities.filter(matches);
  const internalOwners = (catalog.internalOwners ?? []).filter(matches);
  return capabilities.length || internalOwners.length ? renderSessionCatalog({ capabilities, internalOwners }) : null;
}

function availabilityFrom(item, versionManifest) {
  return ownershipAvailability(item, versionManifest).map((row) => `${row.package}@${row.version} [${row.state}]`).join(', ');
}

export function sessionDrift(cwd) {
  if (!cwd) return null;
  try {
    const top = spawnSync('git', ['-C', cwd, 'rev-parse', '--show-toplevel'], { encoding: 'utf8', windowsHide: true, timeout: 5_000 });
    if (top.status !== 0 || !top.stdout.trim()) return null;
    const drift = rightkitDrift(top.stdout.trim(), versions);
    if (!drift.length) return null;
    const report = fileURLToPath(new URL('./rightkit-drift.mjs', import.meta.url));
    return `Review ${drift.length} available updates from repo root with node "${report}"`;
  } catch { return null; }
}

export function ownershipSessionDecision(input = {}) {
  const cli = fileURLToPath(new URL('./ownership-session-hook-cli.mjs', import.meta.url));
  const additionalContext = [
    `Look up RightKit ownership with node "${cli}" --lookup structured-logging`,
    `Replace structured-logging with any capability or package. Use --catalog for all ${catalog.capabilities.length} capabilities.`,
    'Check availability before use. Staged versions need verification & declarations alone do not prove integration.',
    sessionDrift(input?.cwd),
  ].filter(Boolean).join('\n');
  return { hookSpecificOutput: { hookEventName: 'SessionStart', additionalContext } };
}
