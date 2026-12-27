#!/usr/bin/env node
// Batches for publishing crates: the crates of one request, in the order their workspace needs allow. Everything is read from one
// commit with git, never from the working tree.
//   publish-batch.mjs <commit> <crate>...   prints { "batches": [["a", ...], ["b"]] }, the first batch first
import { spawnSync } from "node:child_process";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { crateIndexPath, satisfies } from "./publish.mjs";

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

// What a full sha names never changes, so each file is read once, whichever commit or checkout it is asked for in. That something is
// missing may be true of one checkout only, so that is kept with the checkout.
const FULL_SHA = /^[0-9a-f]{40}$/;
const texts = new Map();
const listings = new Map();
const missing = new Set();
const commits = new Map();
const keyOf = (...parts) => JSON.stringify(parts);

/** The files of a commit as Map path -> the sha of its text, or null for what is no file of this repository (a submodule), in git's order. */
function listing(root, commit) {
  if (listings.has(commit)) return listings.get(commit);
  const files = new Map(git(root, ["ls-tree", "-r", "-z", commit]).split("\0").filter(Boolean).map((line) => {
    const [, type, sha, file] = /^\d+ (\w+) ([0-9a-f]+)\t([^]*)$/.exec(line);
    return [file, type === "blob" ? sha : null];
  }));
  if (FULL_SHA.test(commit)) listings.set(commit, files);
  return files;
}

/** The paths of every file of a commit, in git's order. */
export const listFiles = (root, commit) => new Set(listing(root, commit).keys());

/** What git is asked for to read a file of a commit: the sha of its text once the commit is listed, else its path. */
const nameOf = (commit, file) => listings.get(commit)?.get(file) ?? `${commit}:${file}`;

/** Reads the files of one full commit sha in one start of git, for gitFile and resolveCommit to answer from. It remembers nothing it is not sure of. */
export function loadFiles(root, commit, files) {
  if (!FULL_SHA.test(commit)) return;
  const names = new Set(files.filter((file) => !file.includes("\n")).map((file) => nameOf(commit, file)));
  const wanted = [...names].filter((name) => !texts.has(name) && !missing.has(keyOf(root, name)));
  if (wanted.length === 0 && commits.has(keyOf(root, commit))) return;
  const input = [`${commit}^{commit}`, ...wanted].map((line) => `${line}\n`).join("");
  const result = spawnSync("git", ["-C", root, "cat-file", "--batch"], { input, maxBuffer: MAX_OUTPUT, windowsHide: true });
  if (result.error || result.status !== 0) return;
  let at = 0;
  const next = () => {
    const end = result.stdout.indexOf(10, at);
    const header = result.stdout.toString("utf8", at, end);
    at = end + 1;
    const object = /^([0-9a-f]{40}) (blob|tree|commit|tag) (\d+)$/.exec(header);
    if (!object) return { type: header.endsWith(" missing") ? "missing" : "unknown" };
    const text = result.stdout.toString("utf8", at, at + Number(object[3]));
    at += Number(object[3]) + 1;
    return { sha: object[1], type: object[2], text };
  };
  // Without the commit every file is missing, which says nothing about the commit.
  const named = next();
  if (named.type !== "commit") return;
  commits.set(keyOf(root, commit), named.sha);
  for (const name of wanted) {
    const { type, text } = next();
    if (type === "blob") texts.set(name, text);
    if (type === "missing") missing.add(keyOf(root, name));
  }
}

/** The text of `file` at `commit`, or null when the commit has no such file. */
export function gitFile(root, commit, file) {
  if (listings.get(commit)?.has(file) === false) return null;
  loadFiles(root, commit, [file]);
  const name = nameOf(commit, file);
  if (texts.has(name)) return texts.get(name);
  if (missing.has(keyOf(root, name))) return null;
  const result = spawnSync("git", ["-C", root, "show", `${commit}:${file}`], { encoding: "utf8", maxBuffer: MAX_OUTPUT });
  return result.status === 0 ? result.stdout : null;
}

/** The full sha of `commit` in this checkout; throws when it is not a commit. `files` are read with it, for a caller that needs them next. */
export function resolveCommit(root, commit, files = []) {
  if (!COMMIT_NAME.test(commit)) throw new Error(`not a commit name: ${JSON.stringify(commit)}`);
  loadFiles(root, commit, files);
  const known = commits.get(keyOf(root, commit));
  if (known) return known;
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
  const dirs = [...listFiles(root, commit)].filter((file) => /^crates\/[^/]+\/Cargo\.toml$/.test(file)).map((file) => path.posix.dirname(file));
  loadFiles(root, commit, ["Cargo.toml", "ci/known-red.json", ...dirs.map((dir) => `${dir}/Cargo.toml`)]);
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

function matches(version, req) {
  try { return satisfies(version, req, "cargo"); } catch { return false; }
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
export async function planBatches({ root = ROOT, commit, names, indexBase = "https://index.crates.io", fetchImpl = fetch, withoutRed = false, max = null, rate = false, oneRun = false }) {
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
  const live = new Map();
  // The registry's versions of a crate, read once; a crate is live at the version the workspace has when that version is listed.
  const indexed = new Map();
  const versionsOf = async (name) => {
    if (!indexed.has(name)) indexed.set(name, await liveVersions(name, indexBase, fetchImpl));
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
      if (!live.has(need.name)) live.set(need.name, await liveVersions(need.name, indexBase, fetchImpl));
      if (!live.get(need.name).some((version) => matches(version, need.req))) problems.push(`${name} needs ${need.name} ${need.req}, and no live version of ${need.name} satisfies it`);
    }
  }

  // One run (publication): every crate goes in the one batch, with live crates (the uploader compares them), open crates and at most
  // NEW_NAME_BURST new names, whose count is those with no version listed. Only the refusals above can stop it.
  if (oneRun) {
    const fresh = [];
    for (const name of wanted) if ((await versionsOf(name)).length === 0) fresh.push(name);
    if (fresh.length > NEW_NAME_BURST) problems.push(`${fresh.length} new crate names (${fresh.join(", ")}) in one run: at most ${NEW_NAME_BURST}, as crates.io takes ${NEW_NAME_BURST} new names at once; split the new names across runs`);
    if (problems.length) throw new Error(problems.join("\n"));
    return { batches: [[...wanted].sort()] };
  }
  const reach = new Map(wanted.map((name) => [name, requestedReach(workspace, name, requested)]));
  const cyclic = wanted.filter((name) => reach.get(name).cycle);
  if (cyclic.length) problems.push(`cycle: ${cyclic.join(", ")} need each other and cannot be split into batches`);
  if (problems.length) throw new Error(problems.join("\n"));

  // A new crate name: the registry lists no version of it that is not yanked (read only with rate: the other plans do not read the index).
  const fresh = new Set();
  if (rate) for (const name of wanted) if ((await liveVersions(name, indexBase, fetchImpl)).length === 0) fresh.add(name);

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

/** The list in pieces of `size`, in order; one piece when no size is given. */
function chunk(list, size) {
  if (size === null) return [list];
  const pieces = [];
  for (let i = 0; i < list.length; i += size) pieces.push(list.slice(i, i + size));
  return pieces;
}

/** The command: prints the batches, or names the refusal. Returns the exit code. */
export async function main(args, { root = ROOT, indexBase = "https://index.crates.io", fetchImpl = fetch, rate = true, out = (text) => process.stdout.write(text), err = (text) => process.stderr.write(text) } = {}) {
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
    out(`${JSON.stringify(await planBatches({ root, commit, names, indexBase, fetchImpl, withoutRed, max, rate, oneRun }), null, 2)}\n`);
    return 0;
  } catch (error) {
    err(`publish-batch: ${error.message}\n`);
    return 1;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) process.exitCode = await main(process.argv.slice(2));
