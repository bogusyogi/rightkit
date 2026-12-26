#!/usr/bin/env node
// Batches for publishing crates: the crates of one request, in the order their workspace needs allow. Everything is read from one
// commit with git, never from the working tree.
//   publish-batch.mjs <commit> <crate>...   prints { "batches": [["a", ...], ["b"]] }, the first batch first
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { crateIndexPath, satisfies } from "./publish.mjs";
import { apiClient, crateVersions } from "./owner-upload.mjs";

const ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..", "..");
export const MAX_CRATES = 256;
const CRATE_NAME = /^[A-Za-z0-9_-]+$/;
const COMMIT_NAME = /^[A-Za-z0-9][A-Za-z0-9._/-]*$/;
const SECTION = /^(?:target\.(?:'[^']*'|"[^"]*"|[^.]+)\.)?(dependencies|dev-dependencies|build-dependencies)(?:\.(.+))?$/;
const KIND = { dependencies: "normal", "build-dependencies": "build", "dev-dependencies": "dev" };
const MAX_OUTPUT = 512 * 1024 * 1024;

function git(root, args) {
  const result = spawnSync("git", ["-C", root, ...args], { encoding: "utf8", maxBuffer: MAX_OUTPUT });
  if (result.error || result.status !== 0) throw new Error(`git ${args[0]} failed: ${String(result.stderr || result.error?.message || "").trim().slice(0, 300)}`);
  return result.stdout;
}

/** The text of `file` at `commit`, or null when the commit has no such file. */
export function gitFile(root, commit, file) {
  const result = spawnSync("git", ["-C", root, "show", `${commit}:${file}`], { encoding: "utf8", maxBuffer: MAX_OUTPUT });
  return result.status === 0 ? result.stdout : null;
}

/** The full sha of `commit` in this checkout; throws when it is not a commit. */
export function resolveCommit(root, commit) {
  if (!COMMIT_NAME.test(commit)) throw new Error(`not a commit name: ${JSON.stringify(commit)}`);
  const result = spawnSync("git", ["-C", root, "rev-parse", "--verify", "--quiet", `${commit}^{commit}`], { encoding: "utf8" });
  if (result.status !== 0) throw new Error(`not a commit of this checkout: ${JSON.stringify(commit)}`);
  return result.stdout.trim();
}

/** The part of a TOML line before a comment; a # inside quotes is kept. */
function stripComment(line) {
  let quote = null;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (quote) { if (ch === quote) quote = null; }
    else if (ch === '"' || ch === "'") quote = ch;
    else if (ch === "#") return line.slice(0, i);
  }
  return line;
}

function stringValue(value) {
  const match = /^"([^"]*)"|^'([^']*)'/.exec(value);
  return match ? (match[1] ?? match[2]) : null;
}

/** A dependency's value: a version string, or an inline table with path, version and workspace = true. */
function dependencyValue(value) {
  if (!value.startsWith("{")) return { path: null, version: stringValue(value), inherited: false };
  const field = (key) => {
    const match = new RegExp(`(?:^|[{,])\\s*${key}\\s*=\\s*(?:"([^"]*)"|'([^']*)')`).exec(value);
    return match ? (match[1] ?? match[2]) : null;
  };
  return { path: field("path"), version: field("version"), inherited: /(?:^|[{,])\s*workspace\s*=\s*true\b/.test(value) };
}

/**
 * The fields of a Cargo manifest that publishing reads: the package name and version, every dependency table (normal, build and dev,
 * for every target, also the [dependencies.<name>] form) with its path or version, and the [workspace.dependencies] paths.
 */
export function parseManifest(text) {
  const out = { name: null, version: null, publish: true, deps: [], shared: new Map() };
  let mode = null;
  let kind = null;
  let record = null;
  for (const raw of text.split("\n")) {
    const line = stripComment(raw).trim();
    const header = /^\[\[?(.+?)\]?\]$/.exec(line);
    if (header) {
      const name = header[1].trim();
      mode = null;
      record = null;
      if (name === "package") mode = "package";
      else if (name === "workspace.dependencies") mode = "shared";
      else {
        const section = SECTION.exec(name);
        if (section && section[2]) {
          kind = KIND[section[1]];
          record = { key: section[2].replace(/^["']|["']$/g, ""), kind, path: null, version: null, inherited: false };
          out.deps.push(record);
        } else if (section) { mode = "deps"; kind = KIND[section[1]]; }
      }
      continue;
    }
    const pair = /^("[^"]*"|[A-Za-z0-9_.-]+)\s*=\s*(.*)$/.exec(line);
    if (!pair) continue;
    const key = pair[1].replace(/^"|"$/g, "");
    const value = pair[2];
    if (mode === "package") {
      if (key === "name") out.name = stringValue(value);
      if (key === "version") out.version = stringValue(value);
      if (key === "publish" && value.trim() === "false") out.publish = false;
    } else if (mode === "shared") {
      const shared = dependencyValue(value);
      if (shared.path) out.shared.set(key, { path: shared.path, version: shared.version });
    } else if (mode === "deps") {
      out.deps.push({ key, kind, ...dependencyValue(value) });
    } else if (record) {
      if (key === "path") record.path = stringValue(value);
      if (key === "version") record.version = stringValue(value);
      if (key === "workspace" && value.trim() === "true") record.inherited = true;
    }
  }
  return out;
}

/**
 * The workspace crates of one commit: Map name -> { name, dir, version, needs: [{ name, kind, req }] }. A need is a dependency on another
 * workspace crate by path, normal, build or dev; `req` is its version requirement, or null when it has none.
 */
export function readWorkspace(root, commit) {
  const dirs = git(root, ["ls-tree", "--name-only", "-d", commit, "crates/"]).split("\n").filter(Boolean);
  const shared = parseManifest(gitFile(root, commit, "Cargo.toml") ?? "").shared;
  const manifests = new Map();
  for (const dir of dirs) {
    const text = gitFile(root, commit, `${dir}/Cargo.toml`);
    if (text === null) continue;
    const manifest = parseManifest(text);
    if (manifest.name) manifests.set(dir, manifest);
  }
  const byDir = new Map([...manifests].map(([dir, manifest]) => [dir, manifest.name]));
  const crates = new Map();
  for (const [dir, manifest] of manifests) {
    const needs = [];
    for (const dependency of manifest.deps) {
      // An inherited path is relative to the workspace root, a written one to the crate's own directory.
      const inherited = dependency.inherited ? shared.get(dependency.key) : undefined;
      const relative = dependency.path ?? inherited?.path ?? null;
      if (!relative) continue;
      const target = path.posix.normalize(path.posix.join(dependency.path === null ? "." : dir, relative));
      if (!byDir.has(target)) continue;
      needs.push({ name: byDir.get(target), kind: dependency.kind, req: dependency.version ?? inherited?.version ?? null });
    }
    crates.set(manifest.name, { name: manifest.name, dir, version: manifest.version, publishable: manifest.publish, needs });
  }
  return crates;
}

/** The entries of ci/known-red.json as [{ system, key }], under every system the file names. */
export function knownRedEntries(text) {
  if (text === null) return [];
  return Object.entries(JSON.parse(text)).flatMap(([system, keys]) => Object.keys(keys ?? {}).map((key) => ({ system, key })));
}

/** The keys under which ci/known-red.json names one crate. */
export const redKeys = (name) => [name, `rust:${name}`, `crates/${name}`];

/**
 * The entry of ci/known-red.json that names a crate or an npm package at `commit`, as { system, key }, or null. The keys are the name,
 * rust:<name> and crates/<name>; an npm package also passes its directory (packages/<name>), which is checked with npm:<directory>.
 * Both publishing routes read the file through this function.
 */
export function knownRed(root, commit, name, { dir = null } = {}) {
  const keys = new Set([...redKeys(name), ...(dir === null ? [] : [dir, `npm:${dir}`])]);
  return knownRedEntries(gitFile(root, commit, "ci/known-red.json")).find((entry) => keys.has(entry.key)) ?? null;
}

// crates.io takes this many new crate names at once, then one more every NEW_NAME_INTERVAL minutes; a job lasts JOB_MINUTES.
export const NEW_NAME_BURST = 5;
export const NEW_NAME_INTERVAL = 10;
export const JOB_MINUTES = 60;
export const NEW_NAME_RULE = `crates.io takes ${NEW_NAME_BURST} new crate names at once, then one every ${NEW_NAME_INTERVAL} minutes; waits[i] is the minutes after the start of the run before batch i may start`;

/** The versions of `name` that the registry lists as not yanked; an unknown crate has none. */
export async function liveVersions(name, indexBase, fetchImpl) {
  const response = await fetchImpl(`${indexBase}/${crateIndexPath(name)}`, { signal: AbortSignal.timeout(30_000) });
  if (response.status === 404) return [];
  if (!response.ok) throw new Error(`index read failed for ${name}: HTTP ${response.status}`);
  return (await response.text()).split("\n").filter(Boolean).map((line) => JSON.parse(line)).filter((row) => row.yanked !== true).map((row) => row.vers);
}

/**
 * What the registry lists for `name` as live (not yanked): the version API's answer when it gives one (`api` is its client, null
 * when there is none); the index's answer where the API gives none, a failure included.
 */
export async function liveNow({ name, api = null, indexBase, fetchImpl }) {
  if (api !== null) {
    try {
      return (await crateVersions(name, api)).filter((version) => !version.yanked).map((version) => version.num);
    } catch {
      // no answer from the API: the index answers instead
    }
  }
  return liveVersions(name, indexBase, fetchImpl);
}
function matches(version, req) {
  try { return satisfies(version, req, "cargo"); } catch { return false; }
}
/** Semver order for the versions crates.io lists: numbers first, a pre-release before its release; a pre-release is ordered as text. */
export function compareVersions(a, b) {
  const split = (version) => {
    const dash = version.indexOf("-");
    return { nums: (dash < 0 ? version : version.slice(0, dash)).split(".").map(Number), pre: dash < 0 ? null : version.slice(dash + 1) };
  };
  const x = split(a);
  const y = split(b);
  for (let i = 0; i < 3; i += 1) {
    const d = (x.nums[i] ?? 0) - (y.nums[i] ?? 0);
    if (d !== 0) return d;
  }
  if (x.pre === y.pre) return 0;
  if (x.pre === null) return 1;
  if (y.pre === null) return -1;
  return x.pre < y.pre ? -1 : 1;
}
/** The newest of `versions` that satisfies `req`, or null when none does. */
export function newestSatisfying(versions, req) {
  return versions.filter((version) => matches(version, req)).sort(compareVersions).at(-1) ?? null;
}

/** The requested crates that `start` needs directly or through others, and whether `start` needs itself. */
function requestedReach(workspace, start, requested) {
  const found = new Set();
  const seen = new Set();
  const stack = workspace.get(start).needs.map((need) => need.name);
  let cycle = false;
  while (stack.length) {
    const name = stack.pop();
    if (name === start) { cycle = true; continue; }
    if (seen.has(name)) continue;
    seen.add(name);
    if (requested.has(name)) found.add(name);
    stack.push(...workspace.get(name).needs.map((need) => need.name));
  }
  return { found, cycle };
}

/**
 * Splits the crates into batches: a crate goes after every requested crate it needs, directly or through others. Refuses, naming each
 * problem, what publishing must not do; the registry's live versions are read at `indexBase`.
 */
// `api` is the version API's client (owner-upload.mjs apiClient): what is live is asked there first, and the index only where the API
// gives no answer. Null asks the index alone.
export async function planBatches({ root = ROOT, commit, names, indexBase = "https://index.crates.io", fetchImpl = fetch, api = null, withoutRed = false, max = null, rate = false, oneRun = false, sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms)), now = Date.now, log = (line) => process.stderr.write(`${line}\n`), limitMs = ONE_RUN_WAIT_LIMIT_MS, pollMs = INDEX_POLL_MS }) {
  const requestedNames = [...new Set(names)];
  if (requestedNames.length > MAX_CRATES) throw new Error(`${requestedNames.length} crates requested; the limit is ${MAX_CRATES}`);
  if (requestedNames.length === 0) throw new Error("no crate named");
  if (max !== null && (!Number.isInteger(max) || max < 1)) throw new Error(`--max must be a whole number of at least 1, not ${max}`);
  const badNames = requestedNames.filter((name) => !CRATE_NAME.test(name));
  if (badNames.length) throw new Error(`not a crate name: ${badNames.map((name) => JSON.stringify(name.slice(0, 80))).join(", ")}`);
  const sha = resolveCommit(root, commit);
  const workspace = readWorkspace(root, sha);
  const problems = [];
  const redReasons = new Map();
  for (const name of requestedNames) {
    if (!workspace.has(name)) { problems.push(`${name}: not a crate of this workspace at ${sha}`); continue; }
    const hit = knownRed(root, sha, name);
    if (hit) redReasons.set(name, `listed in ci/known-red.json under ${hit.system} (${hit.key})`);
  }
  if (!withoutRed) for (const [name, reason] of redReasons) problems.push(`${name}: ${reason}; a known-red crate is not published`);
  if (problems.length) throw new Error(problems.join("\n"));
  // Held (withoutRed only): a known-red crate, and a requested crate that needs a held one, directly or through requested crates.
  const heldReasons = new Map(redReasons);
  for (let changed = true; changed;) {
    changed = false;
    for (const name of requestedNames) {
      if (heldReasons.has(name) || !workspace.has(name)) continue;
      const need = workspace.get(name).needs.find((candidate) => heldReasons.has(candidate.name));
      if (need) { heldReasons.set(name, `needs ${need.name}, which is held`); changed = true; }
    }
  }
  const held = requestedNames.filter((name) => heldReasons.has(name)).map((crate) => ({ crate, reason: heldReasons.get(crate) }));
  const wanted = requestedNames.filter((name) => !heldReasons.has(name));

  const requested = new Set(wanted);
  // The registry's versions of a crate, read once; a crate is live at the version the workspace has when that version is listed.
  const indexed = new Map();
  const versionsOf = async (name) => {
    if (!indexed.has(name)) indexed.set(name, await liveNow({ name, api, indexBase, fetchImpl }));
    return indexed.get(name);
  };
  const isLive = async (name) => (await versionsOf(name)).includes(workspace.get(name).version);
  for (const name of wanted) {
    for (const need of workspace.get(name).needs) {
      if (need.req === null) {
        if (need.kind !== "dev") problems.push(`${name} needs ${need.name} by path only: no version requirement, and crates.io refuses it`);
        continue;
      }
      if (requested.has(need.name)) {
        const version = workspace.get(need.name).version;
        if (!matches(version, need.req)) problems.push(`${name} needs ${need.name} ${need.req}, but ${need.name} is ${version} at ${sha}`);
        // In one run only a crate that needs another crate of the run which is not live yet is refused: the pair is named.
        if (oneRun && !(await isLive(need.name))) problems.push(`${name} needs ${need.name}, which is not live yet: ${name} and ${need.name} cannot be published in one run; publish ${need.name} in a run of its own first`);
        continue;
      }
      if (!(await versionsOf(need.name)).some((version) => matches(version, need.req))) problems.push(`${name} needs ${need.name} ${need.req}, and no live version of ${need.name} satisfies it`);
    }
  }

  // One run (publication): every crate goes in the one batch, with live crates (the uploader compares them), open crates and at most
  // NEW_NAME_BURST new names, whose count is those with no version listed. Only the refusals above can stop it.
  if (oneRun) {
    const fresh = [];
    for (const name of wanted) if ((await versionsOf(name)).length === 0) fresh.push(name);
    if (fresh.length > NEW_NAME_BURST) problems.push(`${fresh.length} new crate names (${fresh.join(", ")}) in one run: at most ${NEW_NAME_BURST}, as crates.io takes ${NEW_NAME_BURST} new names at once; split the new names across runs`);
    if (problems.length) throw new Error(problems.join("\n"));
    // Packaging resolves the needs of the run from the index Cargo reads, which can lag the API by minutes: the wait is here, once for all.
    await waitForIndex({ needs: runNeeds(workspace, wanted), versionsOf, indexBase, fetchImpl, sleep, now, log, limitMs, pollMs, label: [...wanted].sort().join(" ") });
    return { batches: [[...wanted].sort()] };
  }
  const reach = new Map(wanted.map((name) => [name, requestedReach(workspace, name, requested)]));
  const cyclic = wanted.filter((name) => reach.get(name).cycle);
  if (cyclic.length) problems.push(`cycle: ${cyclic.join(", ")} need each other and cannot be split into batches`);
  if (problems.length) throw new Error(problems.join("\n"));

  // A new crate name: the registry lists no version of it that is not yanked (read only with rate: the other plans do not read the index).
  const fresh = new Set();
  if (rate) for (const name of wanted) if ((await versionsOf(name)).length === 0) fresh.add(name);

  const level = new Map();
  const levelOf = (name) => {
    if (!level.has(name)) {
      const needed = [...reach.get(name).found];
      level.set(name, needed.length ? 1 + Math.max(...needed.map(levelOf)) : 0);
    }
    return level.get(name);
  };
  const batches = [];
  for (const name of wanted) (batches[levelOf(name)] ??= []).push(name);
  // A batch holds either new crate names (at most NEW_NAME_BURST, whatever max says) or names that are already on the registry.
  const sized = batches.flatMap((batch) => [
    ...chunk(batch.filter((name) => fresh.has(name)).sort(), Math.min(NEW_NAME_BURST, max ?? NEW_NAME_BURST)),
    ...chunk(batch.filter((name) => !fresh.has(name)).sort(), max),
  ]).filter((piece) => piece.length > 0);
  // The k-th new name of the run may start at minute NEW_NAME_INTERVAL * (k - NEW_NAME_BURST) at the earliest; a batch waits for its last name.
  let seen = 0;
  const waits = sized.map((piece) => {
    if (!piece.some((name) => fresh.has(name))) return 0;
    seen += piece.length;
    return Math.max(0, NEW_NAME_INTERVAL * (seen - NEW_NAME_BURST));
  });
  if (rate) {
    const late = waits.findIndex((wait) => wait > JOB_MINUTES);
    if (late >= 0) throw new Error(`batch ${late + 1} of the new crate names would wait ${waits[late]} minutes, and a job lasts ${JOB_MINUTES}; ${NEW_NAME_RULE}; split the new names across runs`);
  }
  const result = rate ? { batches: sized, waits, rule: NEW_NAME_RULE } : { batches: sized };
  return withoutRed ? { ...result, held } : result;
}

// The index Cargo reads can lag crates.io's API by about ten minutes after an upload. One run waits for it before it packages, for at most
// ten minutes (the plan job ends after fifteen), asking every 15 s.
export const ONE_RUN_WAIT_LIMIT_MS = 10 * 60_000;
export const INDEX_POLL_MS = 15_000;

/** The needs of the crates of one run: each (name, requirement) once; a crate's need of itself is not one. */
function runNeeds(workspace, wanted) {
  const found = new Map();
  for (const name of wanted) {
    for (const need of workspace.get(name).needs) {
      if (need.req === null || need.name === name) continue;
      found.set(`${need.name} ${need.req}`, { name: need.name, req: need.req });
    }
  }
  return [...found.values()];
}

/**
 * Waits until the index Cargo reads lists the newest live version (the API's answer) of each need. Asked every `pollMs`, once for all
 * needs together; says once what it waits for; past `limitMs` it ends with the text to start the same line again. A need that no live
 * version satisfies is refused at once, without a wait.
 */
async function waitForIndex({ needs, versionsOf, indexBase, fetchImpl, sleep, now, log, limitMs, pollMs, label }) {
  const indexed = async (name, version) => (await liveVersions(name, indexBase, fetchImpl).catch(() => [])).includes(version);
  const pending = [];
  for (const need of needs) {
    const target = newestSatisfying(await versionsOf(need.name), need.req);
    if (target === null) throw new Error(`${label}: ${need.name} ${need.req} has no live version (crates.io's API): nothing to wait for`);
    if (!(await indexed(need.name, target))) pending.push({ name: need.name, version: target });
  }
  if (pending.length === 0) return;
  const list = (items) => items.map((item) => `${item.name} ${item.version}`).join(", ");
  log(`${label} waits for the index Cargo reads to list ${list(pending)} (crates.io's API lists it as live): up to ${limitMs / 60_000} minutes, asked every ${pollMs / 1000} s`);
  const started = now();
  let open = pending;
  for (;;) {
    await sleep(pollMs);
    const stillOpen = [];
    for (const item of open) if (!(await indexed(item.name, item.version))) stillOpen.push(item);
    open = stillOpen;
    if (open.length === 0) return;
    if (now() - started >= limitMs) {
      throw new Error(`${label}: after ${limitMs / 60_000} minutes the index Cargo reads does not list ${list(open)}, which crates.io's API lists as live; nothing is published. Start the same publication line again: it goes on from here.`);
    }
  }
}

/** The list in pieces of `size`, in order; one piece when no size is given. */
function chunk(list, size) {
  if (size === null) return [list];
  const pieces = [];
  for (let i = 0; i < list.length; i += size) pieces.push(list.slice(i, i + size));
  return pieces;
}

/** The command: prints the batches, or names the refusal. Returns the exit code. */
export async function main(args, { root = ROOT, indexBase = "https://index.crates.io", fetchImpl = fetch, api = apiClient({ fetchImpl }), sleep, now, log, rate = true, out = (text) => process.stdout.write(text), err = (text) => process.stderr.write(text) } = {}) {
  const usage = "usage: publish-batch.mjs [--one-run | --without-red] [--max <n>] <commit> <crate>...\n";
  const rest = [];
  let withoutRed = false;
  let oneRun = false;
  let max = null;
  for (let i = 0; i < args.length; i += 1) {
    if (args[i] === "--without-red") withoutRed = true;
    else if (args[i] === "--one-run") oneRun = true;
    else if (args[i] === "--max") {
      if (!/^[1-9]\d*$/.test(args[i + 1] ?? "")) { err(usage); return 2; }
      max = Number(args[i + 1]);
      i += 1;
    } else if (args[i].startsWith("--")) { err(usage); return 2; }
    else rest.push(args[i]);
  }
  const [commit, ...names] = rest;
  if (!commit || names.length === 0) { err(usage); return 2; }
  try {
    out(`${JSON.stringify(await planBatches({ root, commit, names, indexBase, fetchImpl, api, withoutRed, max, rate, oneRun, sleep, now, log }), null, 2)}\n`);
    return 0;
  } catch (error) {
    err(`publish-batch: ${error.message}\n`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = await main(process.argv.slice(2));
