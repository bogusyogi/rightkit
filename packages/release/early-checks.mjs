// Early checks (Adrian, 30 Nov 2026: "Class A always runs first and fully, before any compile"; "you will not waste time with building to find issues").
// Four refusals the build used to find only after a compile, now found from the committed files before one:
//
//   version-already-sealed  (release tier) the app's version already has a sealed set from a different commit (release-state.mjs refused it only in the package stage).
//   sign-receipt-in-snapshot (release tier) a sign / notarize receipt path that lands inside the snapshot (build-release.mjs refused it only while sealing).
//   qa-runner-pin-mismatch  (compile tier) the release config's qa.version names a managed runner, and a Cargo requirement on rightkit-qa does not admit it.
//   lint-table-not-adopted  (compile tier) the app has Rust but did not adopt the @rightkit/lint rule set, or does not match it.
//
// Every rule is a pure function of the files it is given (the exported commit or snapshot, plus, for the sealed sets and the installed lint package, the
// checked repository's own folders). None runs a compiler, cargo, git or the network, and none writes. This module imports nothing from app-check.mjs
// (app-check registers these rules, so the import would be a cycle) and nothing from qa-contract.mjs (its import graph reaches modules that import app-check).
//
// What an app without the relevant configuration does is stated on each rule: it is skipped, never failed.

import fs from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";

// smol-toml loads on first parse, not at import (as crate-graph.mjs does): app-check.mjs imports this module, and a copy of this
// package without node_modules (a gate snapshot of RightKit's own tree, an installed copy) must still load app-check.
let smolTomlParse;
const parseToml = (text) => (smolTomlParse ??= createRequire(import.meta.url)("smol-toml").parse)(text);

const SKIPPED_TREE = /(^|\/)(node_modules|vendor|target)\//;
const FIXTURE_TREE = /(^|\/)tests\/fixtures\//;
const scanned = (file) => !SKIPPED_TREE.test(file) && !FIXTURE_TREE.test(file);
const configFiles = (files) => files.filter((f) => /(^|\/)right-release\.config\.(?:mjs|json)$/.test(f) && scanned(f));
const dirOf = (file) => (file.includes("/") ? file.slice(0, file.lastIndexOf("/")) : "");
/** `dir/name` as a normalised repository-relative path; "" is the repository root (a trailing slash or a lone "." becomes it). */
const joinRel = (dir, name) => {
  const joined = path.posix.normalize(dir ? `${dir}/${name}` : name || ".").replace(/\/+$/, "");
  return joined === "." ? "" : joined;
};
const readText = (root, rel) => { try { return fs.readFileSync(path.join(root, rel), "utf8"); } catch { return null; } };
const SEMVER = /^\d+\.\d+\.\d+$/;

// ---- the release config, read as text ----------------------------------------------------------------------------------------------------
// The config is a module (right-release.config.mjs) or data (right-release.config.json). A module is never run here: the same text reading
// app-check.mjs's release-config rule uses, limited to string literals. A value that is an expression (a variable, path.join, a template) is
// "unresolved", and a rule that needs it skips that config rather than guess.

/** The text of the `{...}` block that opens at `open` (braces inside strings are not special-cased), or "" when unbalanced. */
function braceBlock(text, open) {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    if (text[i] === "{") depth += 1;
    else if (text[i] === "}" && --depth === 0) return text.slice(open, i + 1);
  }
  return "";
}

/** `block` with every nested {...} blanked, so a regular expression over it sees the block's own keys only (offsets are kept). */
function ownKeys(block) {
  let depth = 0;
  let out = "";
  for (const ch of block) {
    if (ch === "{") { depth += 1; out += depth === 1 ? ch : " "; }
    else if (ch === "}") { depth -= 1; out += depth === 0 ? ch : " "; }
    else out += depth === 1 || ch === "\n" ? ch : " ";
  }
  return out;
}

const blankLineComments = (text) => text.replace(/^[ \t]*\/\/.*$/gm, (m) => " ".repeat(m.length));
const KEY = (name) => `(?<![\\w$.])${name}\\s*:\\s*`;
const LITERAL = "([\"'`])([^\"'`\\n$]*)\\1"; // a string literal with no template substitution
const literalOf = (text, name) => new RegExp(KEY(name) + LITERAL).exec(text)?.[2];

/**
 * What the early checks read from one release config: { app, version, qaVersion, receipts } with undefined for what is not a string literal,
 * receipts as [{ block: "sign"|"notarize", key, value }] (string literals only); or null when the file cannot be read as a config at all.
 */
export function releaseConfigFacts(file, raw) {
  const text = raw.replace(/^﻿/, "");
  if (file.endsWith(".json")) {
    let config;
    try { config = JSON.parse(text); } catch { return null; }
    if (config === null || typeof config !== "object") return null;
    const asString = (v) => (typeof v === "string" ? v : typeof v === "number" ? String(v) : undefined);
    const receipts = [];
    const walk = (node) => {
      if (Array.isArray(node)) { node.forEach(walk); return; }
      if (node === null || typeof node !== "object") return;
      for (const [key, value] of Object.entries(node)) {
        if ((key === "sign" || key === "notarize") && value !== null && typeof value === "object") {
          for (const rk of key === "sign" ? ["receipt", "installerReceipt"] : ["receipt"]) if (typeof value[rk] === "string") receipts.push({ block: key, key: rk, value: value[rk] });
        } else if (key === "preSeal" && value !== null && typeof value === "object") {
          preSeals.push({ cmd: typeof value.cmd === "string" ? value.cmd : undefined, args: Array.isArray(value.args) && value.args.every((a) => typeof a === "string") ? value.args : undefined });
        }
        walk(value);
      }
    };
    const preSeals = [];
    walk(config);
    return { app: asString(config.app), version: asString(config.version), qaVersion: asString(config.qa?.version), receipts, preSeals };
  }
  const source = blankLineComments(text);
  const start = source.search(/export\s+default\s*\{/);
  if (start < 0) return null;
  const blockStart = source.indexOf("{", start);
  const own = ownKeys(braceBlock(source, blockStart)); // offsets are relative to blockStart, and a nested block's braces are blanked
  const app = literalOf(own, "app");
  // `version: "1.2.3"`, `version: version` or the shorthand `version,` resolved through a top-level `const version = "1.2.3"`.
  let version = new RegExp(KEY("version") + "([\"'])([^\"'\\n]+)\\1").exec(own)?.[2];
  if (version === undefined && (new RegExp(KEY("version") + "version\\b").test(own) || /(?<![\w$.:])version\s*[,}]/.test(own))) {
    version = /\bconst\s+version\s*=\s*(["'])([^"'\n]+)\1/.exec(source)?.[2];
  }
  let qaVersion;
  // `own` has the nested block blanked, so only the key is matched there; the block itself is read from `source` at the same offset.
  const qa = /(?<![\w$.])qa\s*:/.exec(own);
  let qaOpen = qa ? blockStart + qa.index + qa[0].length : -1;
  while (qaOpen >= 0 && /\s/.test(source[qaOpen] ?? "")) qaOpen += 1;
  if (qaOpen >= 0 && source[qaOpen] === "{") qaVersion = new RegExp(KEY("version") + "([\"'])([^\"'\\n]+)\\1").exec(ownKeys(braceBlock(source, qaOpen)))?.[2];
  const receipts = [];
  for (const m of source.matchAll(/(?<![\w$.])(sign|notarize)\s*:\s*\{/g)) {
    const blockOwn = ownKeys(braceBlock(source, m.index + m[0].length - 1));
    for (const key of m[1] === "sign" ? ["receipt", "installerReceipt"] : ["receipt"]) {
      const value = literalOf(blockOwn, key);
      if (value !== undefined) receipts.push({ block: m[1], key, value });
    }
  }
  const preSeals = [];
  for (const m of source.matchAll(/(?<![\w$.])preSeal\s*:\s*\{/g)) {
    const blockOwn = ownKeys(braceBlock(source, m.index + m[0].length - 1));
    const cmd = literalOf(blockOwn, "cmd");
    const argsMatch = /(?<![\w$.])args\s*:\s*\[([^\]]*)\]/.exec(blockOwn);
    const args = argsMatch ? [...argsMatch[1].matchAll(/(["'])([^"'\n$]*)\1/g)].map((a) => a[2]) : undefined;
    preSeals.push({ cmd, args });
  }
  return { app, version, qaVersion, receipts, preSeals };
}

// ---- 1. version-already-sealed -----------------------------------------------------------------------------------------------------------

/**
 * Every sealed set under `<repo>/.right-release/sealed/<release id>/<platform>/release-manifest.json` that is readable, as
 * [{ releaseId, app, version, commit }]. A missing folder or an unreadable manifest is skipped (the package stage still verifies the one it uses).
 */
export function sealedSets(repo) {
  const sealedRoot = path.join(repo, ".right-release", "sealed");
  const out = [];
  let releases;
  try { releases = fs.readdirSync(sealedRoot, { withFileTypes: true }); } catch { return out; }
  for (const release of releases) {
    if (!release.isDirectory()) continue;
    let platforms;
    try { platforms = fs.readdirSync(path.join(sealedRoot, release.name), { withFileTypes: true }); } catch { continue; }
    for (const platform of platforms) {
      if (!platform.isDirectory()) continue;
      try {
        const manifest = JSON.parse(fs.readFileSync(path.join(sealedRoot, release.name, platform.name, "release-manifest.json"), "utf8"));
        if (manifest && typeof manifest.app === "string" && typeof manifest.version === "string" && typeof manifest.commit === "string") out.push({ releaseId: String(manifest.releaseId ?? release.name), app: manifest.app, version: manifest.version, commit: manifest.commit });
      } catch { /* no manifest, or not JSON */ }
    }
  }
  return out;
}

/**
 * release-state.mjs (runBuildStateMachine): `${app} version ${version} is already sealed from commit ${other}; bump the version`. The same predicate,
 * asked before the compile: a sealed set of this app and version whose commit is not the checked commit. A set from the same commit is reused, not refused.
 * Skipped: no release config, a config whose app or version is not a string literal, no `.right-release/sealed` folder in the checked repository.
 */
export function versionAlreadySealed({ root, repo, files, commit }) {
  const configs = configFiles(files);
  if (configs.length === 0) return [];
  const sets = sealedSets(repo ?? root);
  if (sets.length === 0) return [];
  const out = [];
  for (const file of configs) {
    const raw = readText(root, file);
    const facts = raw === null ? null : releaseConfigFacts(file, raw);
    if (!facts?.app || !facts.version) continue;
    const seen = new Set();
    for (const set of sets) {
      if (set.app !== facts.app || set.version !== facts.version || set.commit === commit || seen.has(set.commit)) continue;
      seen.add(set.commit);
      out.push({
        file,
        subject: `sealed:${facts.app}@${facts.version}:${set.commit.slice(0, 8)}`,
        problem: `${file}: ${facts.app} version ${facts.version} is already sealed from commit ${set.commit} (${set.releaseId}); this commit is ${commit}. The package stage refuses it ("bump the version before rebuilding") after the build has already compiled`,
        fix: `bump the version of ${facts.app} (the release config and every file that names it) in a new commit; a version is sealed from one commit only`,
      });
    }
  }
  return out;
}

// ---- 2. sign-receipt-in-snapshot ---------------------------------------------------------------------------------------------------------

/**
 * build-release.mjs (sealRelease, `recorded`): a receipt resolved as path.resolve(appRoot, configured) that is not outside the snapshot's app root
 * ("../" first) is "inside the snapshot, which the next sync replaces". From the config alone: a relative string literal that stays under the app root.
 * An absolute path is outside it (it cannot name the snapshot's own temporary folder). Evaluated for sign.receipt, sign.installerReceipt and
 * notarize.receipt, the three keys signing-receipts.mjs reads; qa.journeys.receipt and every other `receipt` key are not signing receipts.
 */
export const receiptInsideSnapshot = (configured) => {
  if (typeof configured !== "string" || configured === "") return false;
  if (path.posix.isAbsolute(configured) || path.win32.isAbsolute(configured)) return false;
  const rel = path.posix.normalize(configured.replaceAll("\\", "/"));
  return rel !== ".." && !rel.startsWith("../");
};

/** Skipped: no release config, no sign or notarize receipt, a receipt that is an expression (a variable, path.join, a template). */
export function signReceiptInSnapshot({ root, files }) {
  const out = [];
  for (const file of configFiles(files)) {
    const raw = readText(root, file);
    const facts = raw === null ? null : releaseConfigFacts(file, raw);
    for (const receipt of facts?.receipts ?? []) {
      if (!receiptInsideSnapshot(receipt.value)) continue;
      out.push({
        file,
        subject: `${receipt.block}.${receipt.key}:${receipt.value}`,
        problem: `${file}: ${receipt.block}.${receipt.key} is "${receipt.value}", a path inside the snapshot, which the next sync replaces; sealing refuses it ("signing receipt ... is inside the snapshot") after the build and the signing have run`,
        fix: `remove ${receipt.block}.${receipt.key} (the receipt then goes under the state root) or point it outside the app root`,
      });
    }
  }
  return out;
}

// ---- 3. qa-runner-pin-mismatch -----------------------------------------------------------------------------------------------------------

/** True when `qa.version` names a managed rightkit-qa release (0.10.17), not the legacy QA plan version ("1"): qa-runner.mjs isRunnerVersion. */
export const isRunnerVersion = (version) => SEMVER.test(String(version ?? ""));

const COMPARATOR = /^(\^|~|=|<=|>=|<|>)?\s*(\d+)(?:\.(\d+|\*|x|X))?(?:\.(\d+|\*|x|X))?(?:-[0-9A-Za-z.-]+)?$/;
const cmp = (a, b) => { for (let i = 0; i < 3; i += 1) if (a[i] !== b[i]) return a[i] < b[i] ? -1 : 1; return 0; };

/**
 * Whether a Cargo version requirement ("=0.10.17", "0.10.17", "^0.10", "~0.10.1", ">=0.10, <0.11", "0.10.*", "*") admits `version` (major.minor.patch).
 * Cargo's own rules for the comparators; a requirement this cannot read admits nothing (so it is reported, not trusted).
 */
export function requirementAdmits(requirement, version) {
  const v = String(version).split(".").map(Number);
  const parts = String(requirement).split(",").map((s) => s.trim()).filter(Boolean);
  if (parts.length === 0) return false;
  return parts.every((part) => {
    if (part === "*") return true;
    const m = COMPARATOR.exec(part);
    if (!m) return false;
    const wild = (x) => x === undefined || x === "*" || x === "x" || x === "X";
    const given = [Number(m[2]), wild(m[3]) ? undefined : Number(m[3]), wild(m[4]) ? undefined : Number(m[4])];
    const low = [given[0], given[1] ?? 0, given[2] ?? 0];
    const op = m[1] ?? ((m[3] === "*" || m[3] === "x" || m[3] === "X" || m[4] === "*" || m[4] === "x" || m[4] === "X") ? "=" : "^");
    if (op === "=") return given.every((g, i) => g === undefined || g === v[i]);
    if (op === ">=") return cmp(v, low) >= 0;
    if (op === ">") return cmp(v, low) > 0;
    if (op === "<") return cmp(v, low) < 0;
    if (op === "<=") return cmp(v, low) <= 0;
    let up;
    if (op === "~") up = given[1] === undefined ? [given[0] + 1, 0, 0] : [given[0], given[1] + 1, 0];
    else if (given[0] > 0 || given[1] === undefined) up = [given[0] + 1, 0, 0];
    else if (given[1] > 0) up = [0, given[1] + 1, 0];
    else up = given[2] === undefined ? [0, 1, 0] : [0, 0, given[2] + 1];
    return cmp(v, low) >= 0 && cmp(v, up) < 0;
  });
}

const DEPENDENCY_TABLES = ["dependencies", "dev-dependencies", "build-dependencies"];
/**
 * The version requirements a parsed Cargo.toml puts on `crate`: [{ requirement }]. Read like qa-contract.mjs cargoQaPins reads them (dependency tables,
 * target-specific tables, [workspace.dependencies]; a path, git or `workspace = true` declaration carries none), from the parsed document
 * instead of line by line, and keeping the operator, which cargoQaPins drops. (cargoQaPins is exported and pure, but qa-contract.mjs is not imported
 * here: its import graph reaches modules that import app-check.mjs.)
 */
export function crateRequirements(doc, crate = "rightkit-qa") {
  const found = [];
  const take = (deps) => {
    if (deps === null || typeof deps !== "object" || !(crate in deps)) return;
    const value = deps[crate];
    if (typeof value === "string") found.push({ requirement: value });
    else if (value !== null && typeof value === "object" && value.path === undefined && value.git === undefined && value.workspace !== true && typeof value.version === "string") found.push({ requirement: value.version });
  };
  for (const table of DEPENDENCY_TABLES) take(doc?.[table]);
  for (const target of Object.values(doc?.target ?? {})) for (const table of DEPENDENCY_TABLES) take(target?.[table]);
  take(doc?.workspace?.dependencies);
  return found;
}

/**
 * Release config `qa.version` (a managed runner, qa-runner.mjs) against every Cargo requirement on rightkit-qa in the manifests under that config's folder
 * (the folder itself when the config is at the repository root): each must admit qa.version. CodeRight had 0.10.15 in the config and =0.10.17 in two crates.
 * Skipped: no release config, no qa block, a qa.version that is the legacy plan value ("1") or not a literal, no rightkit-qa requirement in the manifests,
 * a manifest that does not parse (the cargo-contract rules report those), a dependency by path, git or workspace inheritance.
 */
export function qaRunnerPinMismatch({ root, files }) {
  const out = [];
  const manifests = files.filter((f) => /(^|\/)Cargo\.toml$/.test(f) && scanned(f));
  for (const file of configFiles(files)) {
    const raw = readText(root, file);
    const facts = raw === null ? null : releaseConfigFacts(file, raw);
    if (!facts || !isRunnerVersion(facts.qaVersion)) continue;
    const base = dirOf(file);
    for (const manifest of manifests) {
      if (base && !manifest.startsWith(`${base}/`)) continue;
      const text = readText(root, manifest);
      let doc;
      try { doc = text === null ? null : parseToml(text); } catch { continue; }
      for (const { requirement } of crateRequirements(doc)) {
        if (requirementAdmits(requirement, facts.qaVersion)) continue;
        out.push({
          file: manifest,
          subject: `rightkit-qa:${requirement}!=${facts.qaVersion}`,
          problem: `${manifest} requires rightkit-qa "${requirement}", but ${file} qa.version is ${facts.qaVersion}: the QA runner the gate installs and the crate the journeys build against are different versions`,
          fix: `make them one version: set qa.version in ${file} and the rightkit-qa requirement in ${manifest} to the same release`,
        });
      }
    }
  }
  return out;
}

// ---- 4. lint-table-not-adopted -----------------------------------------------------------------------------------------------------------
//
// "Adopted and matches", from what @rightkit/lint 0.1.0 ships (packages/lint) and what HeardRight (9487dc8a) and Pulse (cef95ce75) did:
//   1. the app declares @rightkit/lint (dependencies or devDependencies of a package.json it commits) and the package is installed where the gate runs;
//   2. every Cargo workspace (and standalone crate) in the commit carries every entry of the installed package's rules/rust.toml at least as strict:
//      [workspace.lints.<group>] for a workspace, [lints.<group>] for a standalone crate;
//   3. every member crate has `[lints] workspace = true`, or is an owner or FFI crate declared in rightkit-lint.json (or package.json "rightkitLint")
//      with its own complete table (owners drop only the entries listed for them; an FFI crate swaps unsafe_code for the [ffi] entries);
//   4. every clippy.toml clippy reads for a member (the nearest one up to the workspace root) carries every key and banned method of the rule set.
// That is the data half of `rightkit-lint check` (rust.mjs check), judged on the committed files with the table read from the installed package
// instead of run through it. The no-waiver half stays with lint-waiver-added, which judges only what a commit adds.

const STRICTNESS = { allow: 0, warn: 1, deny: 2, forbid: 3 };
const LINT_SKIP_DIRS = new Set([".git", "node_modules", "target", "dist", "build", "vendor", ".pnpm-store", "fixtures"]);
const lintScanned = (file) => !file.split("/").some((part) => LINT_SKIP_DIRS.has(part));
const normalizeDir = (dir) => path.posix.normalize(String(dir).replace(/\\/g, "/").replace(/\/+$/, "") || ".").replace(/^\.$/, "");

/** The rule set from an installed rules/rust.toml's text (rust.mjs loadRules); throws on a version other than 1. */
export function parseShippedRules(text) {
  const raw = parseToml(text);
  if (raw.version !== 1) throw new Error(`unsupported rule set version ${raw.version}`);
  return {
    lints: raw.lints ?? {},
    ffi: raw.ffi ?? {},
    clippyKeys: Object.fromEntries(Object.entries(raw.clippy ?? {}).filter(([key]) => key !== "disallowed-methods")),
    bannedMethods: raw.clippy?.["disallowed-methods"] ?? [],
  };
}

/** The app's declarations from rightkit-lint.json or package.json "rightkitLint" at the repository root (rust.mjs loadConfig / normalizeConfig). */
export function lintConfigOf(root, read = (rel) => readText(root, rel)) {
  const own = read("rightkit-lint.json");
  let value = null;
  if (own !== null) value = JSON.parse(own);
  else {
    const pkg = read("package.json");
    if (pkg !== null) value = JSON.parse(pkg).rightkitLint ?? null;
  }
  value ??= {};
  const owners = value.owners ?? {};
  for (const [crate, exempt] of Object.entries(owners)) if (!Array.isArray(exempt) || exempt.length === 0) throw new Error(`owners["${crate}"] must list the entries that crate owns`);
  return {
    workspaces: value.workspaces ?? null,
    owners: new Map(Object.entries(owners).map(([crate, exempt]) => [normalizeDir(crate), new Set(exempt)])),
    ffi: new Set((value.ffi ?? []).map(normalizeDir)),
    adopting: new Set(value.adopting ?? []),
  };
}

const levelOf = (value) => (typeof value === "string" ? value : value && typeof value === "object" && typeof value.level === "string" ? value.level : null);

function missingEntries(table, required, exempt = new Set()) {
  const out = [];
  for (const [group, entries] of Object.entries(required)) {
    for (const [name, level] of Object.entries(entries)) {
      if (exempt.has(name)) continue;
      const have = levelOf(table?.[group]?.[name]);
      if (have === null || STRICTNESS[have] === undefined) out.push({ group, name, level, have: null });
      else if (STRICTNESS[have] < STRICTNESS[level]) out.push({ group, name, level, have });
    }
  }
  return out;
}

function requiredFor(rules, crateRel, config) {
  const exempt = config.owners.get(crateRel) ?? new Set();
  if (!config.ffi.has(crateRel)) return { lints: rules.lints, exempt };
  const lints = {};
  for (const [group, entries] of Object.entries(rules.lints)) lints[group] = Object.fromEntries(Object.entries(entries).filter(([name]) => name !== "unsafe_code"));
  for (const [group, entries] of Object.entries(rules.ffi)) lints[group] = { ...(lints[group] ?? {}), ...entries };
  return { lints, exempt };
}

/**
 * The refusals `rightkit-lint check` would report for these files, minus waivers: [{ kind, file, entry, text }]. `files` are the commit's paths,
 * `read(rel)` the text of one (null when absent). Pure: nothing outside `files` and `read` is consulted.
 */
export function lintTableFindings({ files, read, rules, config }) {
  const out = [];
  const fileSet = new Set(files);
  const exists = (rel) => fileSet.has(rel);
  const docs = new Map();
  const doc = (rel) => {
    if (!docs.has(rel)) {
      try { docs.set(rel, { value: parseToml(read(rel) ?? "") }); } catch (error) { docs.set(rel, { error: String(error.message).split("\n")[0] }); }
    }
    const hit = docs.get(rel);
    if (hit.error !== undefined) { out.push({ kind: "unreadable", file: rel, entry: rel, text: `${rel} is not valid TOML (${hit.error})` }); docs.set(rel, { value: null }); return null; }
    return hit.value;
  };
  const add = (finding) => out.push({ ...finding, adopting: config.adopting.has(finding.entry) });
  const childDirs = (dir) => {
    const prefix = dir ? `${dir}/` : "";
    const names = new Set();
    for (const f of files) if (f.startsWith(prefix)) { const rest = f.slice(prefix.length); const i = rest.indexOf("/"); if (i > 0) names.add(rest.slice(0, i)); }
    return [...names];
  };
  const resolveMembers = (wsDir, workspace) => {
    const excluded = new Set((workspace.exclude ?? []).map((p) => joinRel(wsDir, normalizeDir(p))));
    const members = [];
    for (const pattern of workspace.members ?? []) {
      let dirs = [wsDir];
      for (const segment of normalizeDir(pattern).split("/")) {
        const next = [];
        for (const dir of dirs) {
          if (segment.includes("*")) {
            const matcher = new RegExp(`^${segment.replace(/[.+?^${}()|[\]\\]/g, "\\$&").replace(/\*/g, ".*")}$`);
            for (const name of childDirs(dir)) if (matcher.test(name)) next.push(joinRel(dir, name));
          } else next.push(joinRel(dir, segment));
        }
        dirs = next;
      }
      for (const dir of dirs) if (exists(joinRel(dir, "Cargo.toml")) && !excluded.has(dir)) members.push(dir);
    }
    if (workspace.package === undefined && exists(joinRel(wsDir, "Cargo.toml")) && doc(joinRel(wsDir, "Cargo.toml"))?.package) members.push(wsDir);
    return [...new Set(members)];
  };
  const manifestOf = (dir) => joinRel(dir, "Cargo.toml");
  const manifests = config.workspaces
    ? config.workspaces.map((ws) => joinRel(normalizeDir(ws), "Cargo.toml"))
    : files.filter((f) => /(^|\/)Cargo\.toml$/.test(f) && lintScanned(f));
  const workspaces = [];
  const claimed = new Set();
  for (const manifest of manifests) {
    if (!exists(manifest)) { add({ kind: "workspace-missing", file: manifest, entry: manifest, text: `${manifest} is declared as a workspace in the lint configuration and does not exist` }); continue; }
    const value = doc(manifest);
    if (!value?.workspace) continue;
    const dir = dirOf(manifest);
    const members = resolveMembers(dir, value.workspace);
    for (const member of members) claimed.add(member);
    workspaces.push({ kind: "workspace", dir, manifest, doc: value, members });
  }
  if (!config.workspaces) {
    for (const manifest of manifests) {
      const dir = dirOf(manifest);
      if (claimed.has(dir)) continue;
      const value = doc(manifest);
      if (!value || value.workspace || !value.package) continue;
      workspaces.push({ kind: "standalone", dir, manifest, doc: value, members: [dir] });
    }
  }
  const clippyFor = (crateDir, wsDir) => {
    let dir = crateDir;
    for (;;) {
      for (const name of ["clippy.toml", ".clippy.toml"]) if (exists(joinRel(dir, name))) return joinRel(dir, name);
      if (dir === wsDir) return null;
      const parent = dirOf(dir);
      if (parent === dir) return null;
      dir = parent;
    }
  };
  const clippySeen = new Set();
  for (const ws of workspaces) {
    const rootTable = ws.kind === "workspace" ? ws.doc.workspace.lints : ws.doc.lints;
    const rootRequired = ws.kind === "standalone" ? requiredFor(rules, ws.dir, config) : { lints: rules.lints, exempt: new Set() };
    for (const miss of missingEntries(rootTable, rootRequired.lints, rootRequired.exempt)) add({ kind: miss.have ? "lint-too-loose" : "lint-missing", file: ws.manifest, entry: miss.name, text: `${miss.group}.${miss.name} ${miss.have ? `is "${miss.have}", the rule set requires at least "${miss.level}"` : `= "${miss.level}" is missing`}` });
    if (ws.kind === "workspace") {
      for (const member of ws.members) {
        const manifest = manifestOf(member);
        const value = member === ws.dir ? ws.doc : doc(manifest);
        if (value === null) continue; // not valid TOML: already reported as "unreadable"
        const lints = value.lints;
        const declared = config.owners.has(member) || config.ffi.has(member);
        if (lints?.workspace === true) {
          if (config.ffi.has(member)) add({ kind: "ffi-crate-inherits", file: manifest, entry: member, text: "an FFI owner keeps its own [lints] table so unsafe_code is not forbidden there" });
          continue;
        }
        if (!lints) { add({ kind: "member-not-opted-in", file: manifest, entry: member, text: "no [lints] table: add `[lints]` with `workspace = true`" }); continue; }
        if (!declared) { add({ kind: "member-own-table", file: manifest, entry: member, text: "keeps its own lint table, which only a crate declared as owner or FFI may; use `workspace = true`" }); continue; }
        const required = requiredFor(rules, member, config);
        for (const miss of missingEntries(lints, required.lints, required.exempt)) add({ kind: miss.have ? "lint-too-loose" : "lint-missing", file: manifest, entry: miss.name, text: `${miss.group}.${miss.name} ${miss.have ? `is "${miss.have}", the rule set requires at least "${miss.level}"` : `= "${miss.level}" is missing`}` });
      }
    }
    for (const member of ws.members) {
      const file = clippyFor(member, ws.dir);
      const exempt = config.owners.get(member) ?? new Set();
      const ownFile = file !== null && dirOf(file) === member && config.owners.has(member);
      const key = file === null ? `${ws.dir}::none` : ownFile ? `${file}::${member}` : file;
      if (clippySeen.has(key)) continue;
      clippySeen.add(key);
      const at = file ?? joinRel(ws.dir, "clippy.toml");
      if (file === null) { add({ kind: "clippy-config-missing", file: at, entry: "clippy.toml", text: "no clippy.toml: clippy reads none for this crate, so the banned calls are not banned" }); continue; }
      const value = doc(file);
      if (!value) continue;
      for (const [name, want] of Object.entries(rules.clippyKeys)) if (value[name] !== want) add({ kind: "clippy-key", file, entry: name, text: `${name} is ${JSON.stringify(value[name] ?? null)}, the rule set sets ${JSON.stringify(want)}` });
      if (!(ownFile && exempt.has("disallowed_methods"))) {
        const have = new Set((value["disallowed-methods"] ?? []).map((m) => (typeof m === "string" ? m : m?.path)));
        for (const method of rules.bannedMethods) if (!have.has(method.path)) add({ kind: "clippy-banned-method", file, entry: method.path, text: `${method.path} is not in disallowed-methods` });
      }
    }
  }
  return out;
}

const DEP_KEYS = ["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"];
/** The package.json files in the commit that declare @rightkit/lint: [dir]. */
export function lintDeclarers(files, read) {
  const dirs = [];
  for (const file of files) {
    if (!/(^|\/)package\.json$/.test(file) || !scanned(file)) continue;
    let json;
    try { json = JSON.parse(read(file) ?? ""); } catch { continue; }
    if (DEP_KEYS.some((key) => json?.[key] && typeof json[key] === "object" && "@rightkit/lint" in json[key])) dirs.push(dirOf(file));
  }
  return dirs;
}

/** The installed package's rules/rust.toml, found like Node resolves a dependency: node_modules from each declaring folder up to the repository root. */
export function installedLintRules(repo, dirs) {
  for (const dir of dirs) {
    for (let at = dir; ; at = dirOf(at)) {
      const file = path.join(repo, at, "node_modules", "@rightkit", "lint", "rules", "rust.toml");
      let text;
      try { text = fs.readFileSync(file, "utf8"); } catch { text = null; /* not installed here */ }
      if (text === null) { if (at === "") break; continue; }
      let version = "unknown";
      try { version = JSON.parse(fs.readFileSync(path.join(path.dirname(path.dirname(file)), "package.json"), "utf8")).version ?? version; } catch { /* keep unknown */ }
      return { file, text, version };
    }
  }
  return null;
}

const LINT_FIX = "run `pnpm exec rightkit-lint apply`, then `pnpm exec rightkit-lint check`, and commit the result";
/**
 * Skipped: no release config (not an app), no Cargo.toml outside the skipped trees (no Rust). Refused: Rust and no package.json that declares
 * @rightkit/lint ("not adopted"); declared but not installed in the checked repository (the shipped table cannot be read: "not adopted"); an installed
 * rules/rust.toml that cannot be read; and every place the commit's Cargo and clippy files fall short of the table (lintTableFindings).
 * `tier` is "compile" for the compile tier, where an entry the app lists under `adopting` is tolerated exactly as `rightkit-lint check --tier compile`
 * tolerates it; any other value (release, or no tier given) refuses it too, as `--tier release` does.
 */
export function lintTableNotAdopted({ root, repo, files, tier = null }) {
  if (files.some((f) => String(f).replaceAll("\\", "/") === "packages/release/rightkit-versions.json")) return [];
  if (configFiles(files).length === 0) return [];
  if (!files.some((f) => /(^|\/)Cargo\.toml$/.test(f) && lintScanned(f))) return [];
  const read = (rel) => readText(root, rel);
  const declarers = lintDeclarers(files, read);
  if (declarers.length === 0) return [{ file: "package.json", subject: "not-declared", problem: "the app has Rust and does not adopt the RightKit lint rule set: no package.json in the commit declares @rightkit/lint", fix: `add "@rightkit/lint" (the published version) to a package.json devDependencies, install it, then ${LINT_FIX}` }];
  const installed = installedLintRules(repo ?? root, declarers);
  if (installed === null) return [{ file: `${declarers[0] ? `${declarers[0]}/` : ""}package.json`, subject: "not-installed", problem: `@rightkit/lint is declared but not installed in ${repo ?? root} (no node_modules/@rightkit/lint/rules/rust.toml from ${declarers.map((d) => d || ".").join(", ")} up to the root), so the app's lint tables cannot be compared with the shipped table`, fix: "run `pnpm install`, then check again" }];
  let rules;
  try { rules = parseShippedRules(installed.text); } catch (error) { return [{ file: "package.json", subject: "shipped-table-unreadable", problem: `the installed ${installed.file} cannot be read: ${String(error.message).split("\n")[0]}`, fix: "reinstall @rightkit/lint" }]; }
  let config;
  try { config = lintConfigOf(root, read); } catch (error) { return [{ file: "rightkit-lint.json", subject: "config-unreadable", problem: `the lint configuration cannot be read: ${String(error.message).split("\n")[0]}`, fix: "fix rightkit-lint.json (or package.json rightkitLint)" }]; }
  const strict = tier !== "compile";
  const byKey = new Map();
  for (const f of lintTableFindings({ files, read, rules, config })) {
    if (f.adopting && !strict) continue;
    const key = `${f.file}|${f.kind}`;
    if (!byKey.has(key)) byKey.set(key, { file: f.file, kind: f.kind, texts: [] });
    byKey.get(key).texts.push(f.text);
  }
  return [...byKey.values()].map(({ file, kind, texts }) => ({
    file,
    subject: kind,
    problem: `${file}: ${kind}: ${texts.join("; ")} (the RightKit lint rule set, @rightkit/lint ${installed.version} installed)`,
    fix: LINT_FIX,
  }));
}

// ---- 5. rightkit-pin-behind-feed & 6. preseal-script-missing ----------------------------------------------------------------------------

const semverParts = (v) => (SEMVER.test(String(v ?? "")) ? String(v).split(".").map(Number) : null);
/** True when semver `a` is strictly older than `b`. */
export const semverLt = (a, b) => {
  const pa = semverParts(a);
  const pb = semverParts(b);
  if (!pa || !pb) return false;
  return cmp(pa, pb) < 0;
};

let defaultFeedMemo = null;
function loadDefaultFeed() {
  if (!defaultFeedMemo) defaultFeedMemo = JSON.parse(fs.readFileSync(new URL("./rightkit-versions.json", import.meta.url), "utf8"));
  return defaultFeedMemo;
}

const SKIP_NPM_SPEC = /^(workspace:|file:|link:|git\+|github:|https?:)/i;
const SIMPLE_PIN = /^\s*(?:\^|~|=)?\s*(\d+\.\d+\.\d+)(?:-[0-9A-Za-z.-]+)?\s*$/;

/**
 * EC-05: Direct `@rightkit/*` pins in `package.json` and `rightkit-*` pins in `Cargo.toml` must not sit behind the bundled RightKit
 * release feed (`rightkit-versions.json` `registry.npm` & `registry.cargo`). Skips RightKit itself (`packages/release/rightkit-versions.json`),
 * fixture trees, workspace/path/git/file/link specs, and unparseable manifests.
 */
export function rightkitPinBehindFeed({ root, files, feed = null }) {
  const normFiles = files.map((f) => String(f).replaceAll("\\", "/"));
  if (normFiles.includes("packages/release/rightkit-versions.json")) return [];
  const versions = feed ?? loadDefaultFeed();
  const registryNpm = versions?.registry?.npm ?? {};
  const registryCargo = versions?.registry?.cargo ?? {};
  const out = [];

  for (const file of normFiles) {
    if (!/(^|\/)package\.json$/.test(file) || !scanned(file)) continue;
    const raw = readText(root, file);
    if (raw === null) continue;
    let json;
    try { json = JSON.parse(raw.replace(/^\uFEFF/, "")); } catch { continue; }
    for (const section of DEP_KEYS) {
      const deps = json?.[section];
      if (!deps || typeof deps !== "object") continue;
      for (const [pkg, spec] of Object.entries(deps)) {
        if (!pkg.startsWith("@rightkit/") || typeof spec !== "string") continue;
        const latest = registryNpm[pkg];
        if (!semverParts(latest) || SKIP_NPM_SPEC.test(spec.trim())) continue;
        const m = SIMPLE_PIN.exec(spec);
        if (!m) continue;
        if (semverLt(m[1], latest)) {
          out.push({
            file,
            subject: `${section}:${pkg}`,
            problem: `${file}: ${section} pins ${pkg} at ${spec} (${m[1]}), behind the bundled feed latest ${latest}`,
            fix: `update ${pkg} in ${file} to ${latest} (run the dependency refresh before compiling)`,
          });
        }
      }
    }
  }

  for (const file of normFiles) {
    if (!/(^|\/)Cargo\.toml$/.test(file) || !scanned(file)) continue;
    const raw = readText(root, file);
    if (raw === null) continue;
    let doc;
    try { doc = parseToml(raw.replace(/^\uFEFF/, "")); } catch { continue; }
    const checkTable = (section, deps) => {
      if (!deps || typeof deps !== "object") return;
      for (const [key, value] of Object.entries(deps)) {
        // A renamed dependency (`alias = { package = "rightkit-x", ... }`) is judged as the crate it names, never as its alias.
        const crate = value && typeof value === "object" && typeof value.package === "string" ? value.package : key;
        if (!crate.startsWith("rightkit-")) continue;
        const latest = registryCargo[crate];
        if (!semverParts(latest)) continue;
        if (value && typeof value === "object" && (value.path !== undefined || value.git !== undefined || value.workspace === true)) continue;
        const req = typeof value === "string" ? value : (value && typeof value === "object" && typeof value.version === "string" ? value.version : null);
        if (!req) continue;
        const m = SIMPLE_PIN.exec(req);
        if (!m) continue;
        if (semverLt(m[1], latest)) {
          out.push({
            file,
            subject: `${section}:${crate}`,
            problem: `${file}: [${section}] pins ${crate} at "${req}" (${m[1]}), behind the bundled feed latest ${latest}`,
            fix: `update ${crate} in ${file} to ${latest}`,
          });
        }
      }
    };
    for (const table of DEPENDENCY_TABLES) checkTable(table, doc?.[table]);
    for (const [targetKey, targetVal] of Object.entries(doc?.target ?? {})) {
      for (const table of DEPENDENCY_TABLES) checkTable(`target.${targetKey}.${table}`, targetVal?.[table]);
    }
    checkTable("workspace.dependencies", doc?.workspace?.dependencies);
  }
  return out;
}

const SCRIPT_INTERPRETERS = new Set(["node", "nodejs", "pwsh", "powershell", "powershell.exe", "bash", "sh", "zsh", "python", "python3", "py", "bun", "deno"]);
const SCRIPT_EXT = /\.(?:mjs|cjs|js|ts|mts|cts|ps1|sh|py|rb)$/i;
const extractPreSealScriptRefs = ({ cmd, args }) => {
  const refs = [];
  if (typeof cmd === "string" && cmd.trim()) {
    const c = cmd.trim().replaceAll("\\", "/");
    const base = path.posix.basename(c).toLowerCase();
    if (!SCRIPT_INTERPRETERS.has(base) && (c.includes("/") || SCRIPT_EXT.test(c)) && !path.posix.isAbsolute(c) && !/^[A-Za-z]:/.test(c)) refs.push(c);
  }
  if (Array.isArray(args)) {
    for (let i = 0; i < args.length; i += 1) {
      const a = String(args[i] ?? "").trim().replaceAll("\\", "/");
      if (!a || path.posix.isAbsolute(a) || /^[A-Za-z]:/.test(a) || /^[a-z]+:\/\//i.test(a)) continue;
      if (a.startsWith("-")) {
        if ((a === "-File" || a === "-f") && i + 1 < args.length) {
          const next = String(args[i + 1] ?? "").trim().replaceAll("\\", "/");
          if (next && !next.startsWith("-") && !path.posix.isAbsolute(next) && !/^[A-Za-z]:/.test(next)) refs.push(next);
          i += 1;
        }
        continue;
      }
      if (a.includes("/") || SCRIPT_EXT.test(a)) refs.push(a);
    }
  }
  return [...new Set(refs)];
};

/**
 * EC-06: Every literal relative script path referenced by `preSeal` in `right-release.config.{mjs,json}` must exist in the checked files.
 */
export function preSealScriptMissing({ root, files }) {
  const normFiles = files.map((f) => String(f).replaceAll("\\", "/"));
  const fileSet = new Set(normFiles);
  const out = [];
  for (const configFile of configFiles(normFiles)) {
    const raw = readText(root, configFile);
    const facts = raw === null ? null : releaseConfigFacts(configFile, raw);
    if (!facts?.preSeals?.length) continue;
    const baseDir = dirOf(configFile);
    for (const preSeal of facts.preSeals) {
      for (const ref of extractPreSealScriptRefs(preSeal)) {
        const joined = joinRel(baseDir, ref);
        if (!joined || joined === ".." || joined.startsWith("../")) continue;
        if (!fileSet.has(joined)) {
          out.push({
            file: configFile,
            subject: `preSeal:${ref}`,
            problem: `${configFile}: preSeal references "${ref}" (${joined}), which does not exist in the checked files`,
            fix: `commit ${joined} or fix the target.preSeal script path in ${configFile}`,
          });
        }
      }
    }
  }
  return out;
}

/** The early-check rules, in the shape app-check.mjs registers ({ id, gap, run }). Tiers are decided in app-check.mjs COMPILE_TIER_IDS. */
export const EARLY_CHECK_RULES = Object.freeze([
  { id: "version-already-sealed", gap: "EC-01", run: versionAlreadySealed },
  { id: "sign-receipt-in-snapshot", gap: "EC-02", run: signReceiptInSnapshot },
  { id: "qa-runner-pin-mismatch", gap: "EC-03", run: qaRunnerPinMismatch },
  { id: "lint-table-not-adopted", gap: "EC-04", run: lintTableNotAdopted },
  { id: "rightkit-pin-behind-feed", gap: "EC-05", run: rightkitPinBehindFeed },
  { id: "preseal-script-missing", gap: "EC-06", run: preSealScriptMissing },
]);
