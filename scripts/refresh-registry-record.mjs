#!/usr/bin/env node
// Refreshes ci/published-versions.json `registry` (and its byte copy in build-control-policy) from the registries
// themselves: npm for `registry.npm`, crates.io for `registry.cargo`. The record had been edited by hand in release commits, so
// it fell behind (it said @rightkit/release 0.6.104 while npm had 0.6.118). Run after a publish; commit the result.
// It also adds a crate or package of this repository that a registry serves for the first time, and writes `refreshedAt`, which preflight's
// registry-record-fresh rule reads.
//   node scripts/refresh-registry-record.mjs [--check] [--only <name>]...
// --check exits 1 when the record differs from the registries and writes nothing. Network: pnpm view (the npm registry) and the crates.io index only.
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { execFile } from "node:child_process";
import { workspaceCrates, workspacePackages } from "./preflight.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
export const RECORD = path.join(root, "ci/published-versions.json");
export const COPY = path.join(root, "packages/build-control-policy/src/ownership-session-versions.json");

const semver = /^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/;
const runQuietly = (command, args, options) => new Promise((resolve) => {
  execFile(command, args, options, (error, stdout, stderr) => resolve({ status: error ? error.code ?? 1 : 0, stdout, stderr }));
});
export async function npmLatest(name, run = runQuietly) {
  const r = await run("pnpm", ["view", name, "version", "--json"], { encoding: "utf8", windowsHide: true, timeout: 60000, shell: process.platform === "win32" });
  if (/\bE404\b/.test(`${r.stderr}${r.stdout}`)) return { error: `npm has no package ${name}`, absent: true };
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
  return newestStable(await response.text()) ?? { yanked: true };
}
export async function cratesLatest(name, get = fetch) {
  try {
    const v = await cargoIndexLatest(name, get);
    if (v?.yanked) return v;
    return v ? { version: v } : { error: `the crates.io index has no crate ${name}`, absent: true };
  } catch (error) { return { error: error.message }; }
}
/**
 * The registry record with every recorded entry set to what its registry serves. A name in `units` that is not recorded is added when its
 * registry serves it; a recorded name is never removed. A crate whose every stable version is yanked keeps its entry: crates.io never
 * takes that version again.
 */
export async function refreshed(record, { npm = npmLatest, crates = cratesLatest, only = [], units = {} } = {}) {
  const next = structuredClone(record);
  const changes = [], errors = [];
  for (const [ecosystem, lookup] of [["npm", npm], ["cargo", crates]]) {
    const recorded = record.registry?.[ecosystem] ?? {};
    const names = [...new Set([...Object.keys(recorded), ...(units[ecosystem] ?? [])])].sort().filter((name) => !only.length || only.includes(name));
    const found = new Map();
    // 16 at a time: one by one, the crates alone took a minute.
    for (let at = 0; at < names.length; at += 16) {
      await Promise.all(names.slice(at, at + 16).map(async (name) => found.set(name, await lookup(name))));
    }
    for (const name of names) {
      const have = recorded[name]; const got = found.get(name);
      if (got.yanked || (got.absent && have === undefined)) continue; // nothing served now, or not published yet
      if (got.error) { errors.push(`${ecosystem} ${name}: ${got.error}`); continue; }
      if (got.version !== have) { next.registry[ecosystem][name] = got.version; changes.push(`${ecosystem} ${name}: ${have ?? "new"} -> ${got.version}`); }
    }
    if (names.some((name) => recorded[name] === undefined && next.registry?.[ecosystem]?.[name])) {
      next.registry[ecosystem] = Object.fromEntries(Object.entries(next.registry[ecosystem]).sort(([a], [b]) => (a < b ? -1 : 1)));
    }
  }
  return { next, changes, errors };
}

async function main(argv) {
  const check = argv.includes("--check");
  const only = argv.flatMap((a, i) => (argv[i - 1] === "--only" ? [a] : []));
  const text = readFileSync(RECORD, "utf8");
  const { next, changes, errors } = await refreshed(JSON.parse(text), {
    only, units: { cargo: [...workspaceCrates(root).keys()], npm: [...workspacePackages(root)].filter(([, pkg]) => !pkg.manifest.private).map(([name]) => name) },
  });
  for (const line of changes) console.log(line);
  for (const line of errors) console.error(`refresh-registry-record: ${line}`);
  if (errors.length) return 2;
  if (check) return changes.length ? 1 : 0;
  // A look at a few names says nothing about the others, so it leaves the date alone.
  if (!only.length) next.refreshedAt = new Date().toISOString();
  if (changes.length || !only.length) {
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
