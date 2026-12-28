#!/usr/bin/env node
// Refreshes ci/published-versions.json `registry` (and its byte copy in build-control-policy) from the registries
// themselves: npm for `registry.npm`, crates.io for `registry.cargo`. The record had been edited by hand in release commits, so
// it fell behind (it said @rightkit/release 0.6.104 while npm had 0.6.118). Run after a publish; commit the result.
//   node scripts/refresh-registry-record.mjs [--check] [--only <name>]...
// --check exits 1 when the record differs from the registries and writes nothing. Network: pnpm view (the npm registry) and the crates.io index only.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
export const RECORD = path.join(root, "ci/published-versions.json");
export const COPY = path.join(root, "packages/build-control-policy/src/ownership-session-versions.json");

const semver = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
export function npmLatest(name, run = spawnSync) {
  const r = run("pnpm", ["view", name, "version", "--json"], { encoding: "utf8", windowsHide: true, timeout: 60000, shell: process.platform === "win32" });
  if (r.status !== 0) return { error: String(r.stderr || r.stdout || `pnpm view exited ${r.status}`).trim().split("\n").pop() };
  const v = JSON.parse(String(r.stdout));
  return semver.test(v) ? { version: v } : { error: `pnpm view returned ${JSON.stringify(v)}` };
}
/** The highest stable, unyanked version in a crate's index file; null when it has none. */
export function newestStable(indexText) {
  const stable = indexText.split(/\r?\n/).filter((line) => line.trim()).map((line) => JSON.parse(line))
    .filter((record) => !record.yanked && /^\d+\.\d+\.\d+(\+|$)/.test(record.vers)).map((record) => record.vers);
  const parts = (version) => version.split("+")[0].split(".").map(Number);
  return stable.sort((a, b) => { const [x, y] = [parts(a), parts(b)]; return x[0] - y[0] || x[1] - y[1] || x[2] - y[2]; }).at(-1) ?? null;
}
/** Reads the index CDN, not crates.io/api: the API answers 429 when every crate is asked in one run. */
async function cargoIndexLatest(name, get) {
  if (!/^[a-z0-9_-]{4,}$/i.test(name)) throw new Error(`invalid crate name: ${name}`);
  const lower = name.toLowerCase();
  const url = `https://index.crates.io/${lower.slice(0, 2)}/${lower.slice(2, 4)}/${lower}`;
  const response = await get(url, { headers: { accept: "text/plain", "user-agent": "refresh-registry-record" }, signal: AbortSignal.timeout(15_000) });
  if (response.status === 404) return null;
  if (!response.ok) throw new Error(`${url}: HTTP ${response.status}`);
  return newestStable(await response.text());
}
export async function cratesLatest(name, get = fetch) {
  try {
    const v = await cargoIndexLatest(name, get);
    return v ? { version: v } : { error: `the crates.io index has no stable version of ${name}` };
  } catch (error) { return { error: error.message }; }
}
/** The registry record with every recorded entry set to what its registry serves; never adds or removes a name. */
export async function refreshed(record, { npm = npmLatest, crates = cratesLatest, only = [] } = {}) {
  const next = structuredClone(record);
  const changes = [], errors = [];
  for (const [ecosystem, lookup] of [["npm", npm], ["cargo", crates]]) {
    for (const [name, have] of Object.entries(record.registry?.[ecosystem] ?? {})) {
      if (only.length && !only.includes(name)) continue;
      const got = await lookup(name);
      if (got.error) { errors.push(`${ecosystem} ${name}: ${got.error}`); continue; }
      if (got.version !== have) { next.registry[ecosystem][name] = got.version; changes.push(`${ecosystem} ${name}: ${have} -> ${got.version}`); }
    }
  }
  return { next, changes, errors };
}

async function main(argv) {
  const check = argv.includes("--check");
  const only = argv.flatMap((a, i) => (argv[i - 1] === "--only" ? [a] : []));
  const text = readFileSync(RECORD, "utf8");
  const { next, changes, errors } = await refreshed(JSON.parse(text), { only });
  for (const line of changes) console.log(line);
  for (const line of errors) console.error(`refresh-registry-record: ${line}`);
  if (errors.length) return 2;
  if (check) return changes.length ? 1 : 0;
  if (changes.length) {
    const out = `${JSON.stringify(next, null, 2)}\n`;
    writeFileSync(RECORD, out);
    writeFileSync(COPY, out);
  }
  console.log(`refresh-registry-record: ${changes.length} change(s)`);
  return 0;
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).then((code) => { process.exitCode = code; }, (error) => { console.error(error); process.exitCode = 2; });
}
