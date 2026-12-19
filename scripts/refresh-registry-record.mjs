#!/usr/bin/env node
// Refreshes packages/release/rightkit-versions.json `registry` (and its byte copy in build-control-policy) from the registries
// themselves: npm for `registry.npm`, crates.io for `registry.cargo`. The record had been edited by hand in release commits, so
// it fell behind (it said @rightkit/release 0.6.104 while npm had 0.6.118). Run after a publish; commit the result.
//   node scripts/refresh-registry-record.mjs [--check] [--only <name>]...
// --check exits 1 when the record differs from the registries and writes nothing. Network: pnpm view (the npm registry) and the crates.io API only.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "node:child_process";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
export const RECORD = path.join(root, "packages/release/rightkit-versions.json");
export const COPY = path.join(root, "packages/build-control-policy/src/ownership-session-versions.json");

const semver = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
export function npmLatest(name, run = spawnSync) {
  const r = run("pnpm", ["view", name, "version", "--json"], { encoding: "utf8", windowsHide: true, timeout: 60000, shell: process.platform === "win32" });
  if (r.status !== 0) return { error: String(r.stderr || r.stdout || `pnpm view exited ${r.status}`).trim().split("\n").pop() };
  const v = JSON.parse(String(r.stdout));
  return semver.test(v) ? { version: v } : { error: `pnpm view returned ${JSON.stringify(v)}` };
}
export async function cratesLatest(name, get = fetch) {
  const res = await get(`https://crates.io/api/v1/crates/${encodeURIComponent(name)}`, { headers: { "user-agent": "rightkit-registry-record" } });
  if (!res.ok) return { error: `crates.io HTTP ${res.status}` };
  const v = (await res.json())?.crate?.max_stable_version ?? null;
  return v && semver.test(v) ? { version: v } : { error: `crates.io returned ${JSON.stringify(v)}` };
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
