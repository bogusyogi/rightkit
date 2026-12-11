// Canonical RightKit application plumbing generator & drift checker (`right-release sync`).
// Pure zero-compile Node/ESM (P1-7: no bootstrap cycle). Reads app-owned facts from existing
// `right-release.config.*`, Cargo manifests, Tauri configs, and build scripts; renders or verifies
// standardized `gate.json`, `rust-toolchain.toml`, the Option B `[profile.release]` table (Adrian, 11 Dec 2026),
// `.cargo/config.toml` hygiene, and `package.json` door scripts without overwriting app-owned config.
//
// What a workspace's `reads` hold mirrors `rustright/qualification-gate/src/standard/inputs.go`: the crates the
// workspace compiles (its Cargo root, that root's members, every crate they reach by `path`), every file
// `include_str!`/`include_bytes!` names, every path a build script watches, and a Tauri app's frontend and bundled
// files. Nothing here compiles or runs Cargo: the closure is read from the committed manifests, so the output is
// the same on every machine.

import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { parse as parseToml } from "smol-toml";
import { CARGO_PROFILE_TEMPLATE, checkManifestProfiles, loadCargoProfileTemplate } from "./cargo-profile-contract.mjs";
import { defaultReleaseConfigFile, isJsonReleaseConfig } from "./release-config.mjs";

const PACKAGE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)));
export const STANDARD_VERSION = "2026-12-11.2";
export const CANONICAL_RUST_CHANNEL = "1.100.1";
export const CANONICAL_RUST_COMPONENTS = Object.freeze(["rustfmt", "clippy"]);
export const CANONICAL_TOOLCHAIN_TOML = `[toolchain]\nchannel = "${CANONICAL_RUST_CHANNEL}"\ncomponents = ["rustfmt", "clippy"]\n`;
// Option B: exactly strip = "symbols"; panic = "unwind" (Cargo's default) may stay where it already is.
export const CANONICAL_RELEASE_PROFILE = Object.freeze({ strip: "symbols" });
// Every Cargo command of a Tauri workspace clears the bundled files the commit does not have (S3): a package step makes them.
export const TAURI_CLEAR_CONFIG = '{"bundle":{"externalBin":null,"resources":null}}';

// Mirror of rustright/qualification-gate/src/run.go machineEnv so undeclared compile-time vars are detected.
const MACHINE_ENV = new Set(
  (
    "PATH HOME USER LOGNAME USERNAME SHELL LANG LC_ALL LC_CTYPE TZ TMPDIR TMP TEMP " +
    "CARGO_HOME RUSTUP_HOME XDG_CACHE_HOME XDG_CONFIG_HOME XDG_DATA_HOME XDG_RUNTIME_DIR SSH_AUTH_SOCK " +
    "HTTP_PROXY HTTPS_PROXY NO_PROXY ALL_PROXY SSL_CERT_FILE SSL_CERT_DIR " +
    "SYSTEMROOT SYSTEMDRIVE WINDIR COMSPEC PATHEXT USERPROFILE HOMEDRIVE HOMEPATH APPDATA LOCALAPPDATA PROGRAMDATA ALLUSERSPROFILE PUBLIC " +
    "PROGRAMFILES PROGRAMFILES(X86) PROGRAMW6432 COMMONPROGRAMFILES COMMONPROGRAMFILES(X86) COMMONPROGRAMFILESW6432 " +
    "COMPUTERNAME OS NUMBER_OF_PROCESSORS PROCESSOR_ARCHITECTURE"
  ).split(" "),
);
const CARGO_BUILTIN_PREFIXES = ["CARGO_", "OUT_DIR", "TARGET", "HOST", "PROFILE", "OPT_LEVEL", "DEBUG", "NUM_JOBS", "RUSTC", "RUSTDOC", "RUSTFLAGS", "DEP_", "DOCS_RS"];
const VITE_BUILTIN_ENV = new Set(["DEV", "PROD", "MODE", "SSR", "BASE_URL"]);
const SECRET_ENV_PATTERN = /(?:SECRET|TOKEN|PRIVATE_KEY|PASSWORD|PASSWD|API_KEY|SIGNING_KEY|CERTIFICATE|AUTH_KEY|CLIENT_SECRET|CREDENTIAL)/i;
const FIXTURE_DIR_PATTERN = /(^|\/)(?:fixtures?|testdata|examples?|vendor|archive|out|node_modules|target|\.work|\.factory-work|\.sandbox|dogfood|fixture-app|sample-app|probes|spikes|ci\/consumers)\//;

// What gate-standard reads (inputs.go / main.go), as the same patterns.
const RE_INCLUDED = /\binclude_(?:str|bytes)!\s*\(\s*"([^"]+)"/g;
const RE_RERUN = /cargo::?rerun-if-changed=([^"{}\s)]+|\{[A-Za-z_][A-Za-z0-9_]*\})/g;
const RE_STR_CONST = /\bconst\s+([A-Za-z_][A-Za-z0-9_]*)\s*:\s*&(?:'static\s+)?str\s*=\s*"([^"]+)"/g;
const RE_COMPILE_ENV = /\b(?:option_)?env!\s*\(\s*"([A-Za-z_][A-Za-z0-9_]*)"/g;
const RE_SCRIPT_ENV = /\benv::var(?:_os)?\s*\(\s*"([A-Za-z_][A-Za-z0-9_]*)"|rerun-if-env-changed=([A-Za-z_][A-Za-z0-9_]*)/g;
const RE_RUSTC_ENV = /cargo::?rustc-env=([A-Za-z_][A-Za-z0-9_]*)/g;
const RE_PATH_VALUE = /\bpath\s*=\s*"([^"]+)"/g;
const RE_MEMBERS = /\bmembers\s*=\s*\[([\s\S]*?)\]/;
const RE_FETCHES = /\b(?:reqwest|ureq|attohttpc|curl|hyper)::|Command::new\(\s*"(?:curl|wget)(?:\.exe)?"/;
const RE_WRITES_FILES = /\bfs::(?:write|copy|create_dir_all|rename)\b|\bFile::create\b|\bOpenOptions\b/;
const RE_WATCHES_GIT = /rerun-if-changed=[^"\n]*\.git\b|\bgit\b["',\s]+["']?(?:rev-parse|describe|log)|GATE_COMMIT|Command::new\(\s*"git"/;
const RE_COMPILES = /\bcargo\s+(?:build|test|clippy|check|doc|rustc)\b/;
const RE_WRAPPER = /sccache|RUSTC_WRAPPER|rustc-wrapper|RUSTC_WORKSPACE_WRAPPER/i;
const SCRIPTED_EXT = new Set([".sh", ".bash", ".ps1", ".psm1", ".cmd", ".bat", ".js", ".mjs", ".cjs", ".ts", ".py", ".rs", ".yml", ".yaml", ".json"]);
const CI_INPUTS = ["expected_sha", "expected_tree", "request_id"];
const CARGO_SETS = /^(?:CARGO|CARGO_.*|OUT_DIR|TARGET|HOST|NUM_JOBS|OPT_LEVEL|DEBUG|PROFILE|RUSTC|RUSTC_.*|RUSTDOC|DEP_.*|DOCS_RS|GATE_COMMIT)$/;

const toPosix = (p) => String(p).replace(/\\/g, "/").replace(/^\.\//, "").replace(/\/+$/, "") || ".";
const clean = (p) => path.posix.normalize(String(p).replace(/\\/g, "/")).replace(/\/+$/, "") || ".";
const pjoin = (...parts) => clean(path.posix.join(...parts));
const under = (p, r) => { const root = clean(r); return root === "." || p === root || p.startsWith(`${root}/`); };
const coveredBy = (p, reads) => reads.some((r) => under(p, r));
const globRe = (pattern) => new RegExp(`^${pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, "[^/]*").replace(/\?/g, "[^/]")}$`);
const readText = (file) => { try { return fs.readFileSync(file, "utf8"); } catch { return null; } };
const readJson = (file) => { try { return JSON.parse(fs.readFileSync(file, "utf8").replace(/^﻿/, "")); } catch { return null; } };
const isTable = (v) => v && typeof v === "object" && !Array.isArray(v);

function git(repo, args) {
  const r = spawnSync("git", ["-C", repo, ...args], { encoding: "utf8", windowsHide: true, maxBuffer: 1 << 26 });
  return r.status === 0 ? String(r.stdout ?? "").trim() : "";
}

function trackedFiles(repo) {
  const raw = git(repo, ["ls-files", "-z"]);
  return raw ? raw.split("\0").filter(Boolean) : [];
}

function isFixture(rel) {
  return FIXTURE_DIR_PATTERN.test(rel);
}

// The crate a file is part of: the nearest folder above it with a manifest ("-" for none), as inputs.go owner().
function ownerOf(file, fileSet) {
  for (let d = path.posix.dirname(file); ; d = path.posix.dirname(d)) {
    if (fileSet.has(pjoin(d, "Cargo.toml"))) return d;
    if (d === "." || d === "/") return "-";
  }
}

// Classify a compile-time env var name per P0-4 security classification.
export function classifyBuildEnv(name) {
  if (MACHINE_ENV.has(name) || VITE_BUILTIN_ENV.has(name) || CARGO_BUILTIN_PREFIXES.some((p) => name.startsWith(p))) return "builtin";
  if (SECRET_ENV_PATTERN.test(name)) return "secret";
  return "build-input";
}

// App-owned overrides live in `right-release.standard.json` (strict JSON, never executed); a JSON release
// config's `standard` block is read when the sidecar is absent.
export const STANDARD_SIDECAR = "right-release.standard.json";
export function readAppManifestFacts(repo) {
  const configFile = defaultReleaseConfigFile(repo);
  const hasCfg = fs.existsSync(path.join(repo, configFile));
  const side = readJson(path.join(repo, STANDARD_SIDECAR));
  const legacy = hasCfg && isJsonReleaseConfig(configFile) ? (readJson(path.join(repo, configFile)) ?? {}).standard : null;
  const std = side ?? legacy ?? {};
  const obj = (v) => (isTable(v) ? v : {});
  const arr = (v) => (Array.isArray(v) ? v : []);
  const tc = obj(std.toolchain);
  return {
    configFile: hasCfg ? configFile : null,
    sidecar: side ? STANDARD_SIDECAR : null,
    capabilities: arr(std.capabilities),
    excludeWorkspaces: arr(std.excludeWorkspaces),
    envAllow: arr(std.env),
    extraReads: obj(std.extraReads),
    ciWorkflow: typeof std.ciWorkflow === "string" ? std.ciWorkflow : null,
    toolchain: { profile: typeof tc.profile === "string" ? tc.profile : null, targets: arr(tc.targets) },
    fingerprints: arr(std.fingerprints),
    // { [workspaceId]: { features?: string[], extraB?: (string|step)[], extraPackage?: (string|step)[], systems?: string[], onePass?: boolean } }
    workspaceOverrides: obj(std.workspaces),
  };
}

// Drop child paths a parent entry already covers.
function collapseReads(entries) {
  const sorted = [...new Set(entries)].sort((a, b) => a.length - b.length || a.localeCompare(b));
  const minimal = [];
  for (const entry of sorted) {
    if (minimal.some((parent) => entry === parent || entry.startsWith(`${parent}/`))) continue;
    minimal.push(entry);
  }
  return minimal.sort();
}

// The Cargo roots a step list's workspaces compile (inputs.go compiledRoots): the workspace folder's manifest, else the
// `[workspace]` manifest one folder below it (a Tauri frontend folder with its Cargo root in src-tauri).
export function compiledCargoRoots(workspaces, fileSet, read) {
  const out = [];
  for (const ws of Array.isArray(workspaces) ? workspaces : []) {
    if (!ws || typeof ws.dir !== "string") continue;
    const dir = clean(`/${ws.dir}`).replace(/^\/+|\/+$/g, "") || ".";
    const root = pjoin(dir, "Cargo.toml");
    if (fileSet.has(root)) { out.push(root); continue; }
    for (const f of [...fileSet].sort()) {
      if (path.posix.basename(f) === "Cargo.toml" && clean(path.posix.dirname(path.posix.dirname(f))) === dir && String(read(f) ?? "").includes("[workspace]")) out.push(f);
    }
  }
  return [...new Set(out)];
}

// The crates a workspace compiles and the folders and files that make them read (S1): its Cargo root, that root's
// members, every crate those reach by `path`; a crate is read whole, a virtual root and a root package by manifest and sources.
function crateClosure(info, ws) {
  const files = info.fileSet;
  const dir = clean(`/${ws.dir}`).replace(/^\/+|\/+$/g, "") || ".";
  const crates = [];
  const members = new Set();
  const needs = new Set();
  const warnings = [];
  const seen = new Set();
  const text = (crate) => info.readRepo(pjoin(crate, "Cargo.toml")) ?? "";
  const visit = (crate, viaMember = false) => {
    const c = clean(crate);
    if (viaMember) members.add(c);
    if (seen.has(c) || !files.has(pjoin(c, "Cargo.toml"))) return;
    seen.add(c);
    crates.push(c);
  };
  if (files.has(pjoin(dir, "Cargo.toml"))) { visit(dir, true); }
  else {
    for (const f of [...files].sort()) {
      if (path.posix.basename(f) === "Cargo.toml" && clean(path.posix.dirname(path.posix.dirname(f))) === dir && (info.readRepo(f) ?? "").includes("[workspace]")) visit(path.posix.dirname(f), true);
    }
  }
  for (let i = 0; i < crates.length; i += 1) {
    const crate = crates[i];
    const manifest = text(crate);
    const hasPackage = manifest.includes("[package]");
    needs.add(crate);
    if (crate === "." || !hasPackage) {
      needs.delete(crate);
      needs.add(pjoin(crate, "Cargo.toml"));
      if (hasPackage) {
        needs.add(pjoin(crate, "src"));
        // The rest of a root package's own build (the checker names only its manifest and src).
        for (const extra of ["build.rs", "tests", "benches", "examples"]) if (info.treePaths.has(pjoin(crate, extra))) needs.add(pjoin(crate, extra));
      }
    }
    const list = RE_MEMBERS.exec(manifest);
    if (list) {
      for (const pattern of list[1].matchAll(/"([^"]+)"/g)) {
        const re = globRe(pjoin(crate, pattern[1], "Cargo.toml"));
        for (const f of [...files].sort()) if (re.test(f)) visit(path.posix.dirname(f), true);
      }
    }
    for (const m of manifest.matchAll(RE_PATH_VALUE)) {
      if (m[1].endsWith(".rs")) { // a target's source, inside the crate: a root package reads it by path
        if (crate === "." && !coveredBy(pjoin(crate, m[1]), [...needs])) needs.add(pjoin(crate, m[1]));
        continue;
      }
      const target = pjoin(crate, m[1]);
      if (target === ".." || target.startsWith("../")) { warnings.push(`workspace ${ws.id}: ${crate}/Cargo.toml reads ${m[1]}, outside the repository`); continue; }
      visit(target);
    }
  }
  // A crate reached by `path` that inherits (`workspace = true`) reads the Cargo root of the workspace it sits in: that manifest keys the build too.
  for (const crate of crates) {
    if (crate === dir || !/\bworkspace\s*=\s*true\b/.test(text(crate))) continue;
    for (let d = path.posix.dirname(crate); d !== "." && d !== "/"; d = path.posix.dirname(d)) {
      const manifest = pjoin(d, "Cargo.toml");
      if (files.has(manifest) && (info.readRepo(manifest) ?? "").includes("[workspace]")) {
        if (!seen.has(d)) needs.add(manifest);
        break;
      }
    }
  }
  return { crates, members, needs: [...needs], warnings };
}

// Libraries, doctests and test files of the workspace's own packages, from the manifests (never from running Cargo).
function packageFacts(info, ws, closure) {
  const files = info.fileSet;
  let hasLib = false;
  let hasDocLib = false;
  const root = closure.crates[0];
  let excluded = [];
  try {
    const parsed = parseToml(info.readRepo(pjoin(root ?? ".", "Cargo.toml")) ?? "");
    excluded = (Array.isArray(parsed.workspace?.exclude) ? parsed.workspace.exclude : []).filter((e) => typeof e === "string").map((e) => globRe(pjoin(root, e)));
  } catch { /* ignore */ }
  for (const crate of closure.crates) {
    if (!closure.members.has(crate) || excluded.some((re) => re.test(crate))) continue;
    let parsed = {};
    try { parsed = parseToml(info.readRepo(pjoin(crate, "Cargo.toml")) ?? ""); } catch { continue; }
    if (!parsed.package) continue;
    const lib = isTable(parsed.lib) ? parsed.lib : {};
    const libPath = pjoin(crate, typeof lib.path === "string" ? lib.path : "src/lib.rs");
    if (!files.has(libPath)) continue;
    hasLib = true;
    const types = Array.isArray(lib["crate-type"]) ? lib["crate-type"] : ["lib"];
    if (lib.doctest !== false && (lib["proc-macro"] === true || types.some((t) => t === "lib" || t === "rlib"))) hasDocLib = true;
  }
  return { hasLib, hasDocLib };
}

// Inspect Tauri configs, build.rs hazards, .cargo/config.toml, staging scripts, and compile-time env vars.
export function discoverRepo(repo) {
  const absRepo = path.resolve(repo);
  const files = trackedFiles(absRepo);
  const fileSet = new Set(files);
  const treePaths = new Set(["."]);
  for (const f of files) for (let d = f; d !== "." && !treePaths.has(d); d = path.posix.dirname(d)) treePaths.add(d);
  const textCache = new Map();
  const readRepo = (rel) => {
    if (!textCache.has(rel)) textCache.set(rel, readText(path.join(absRepo, rel)));
    return textCache.get(rel);
  };
  const committed = (p) => treePaths.has(clean(p));
  const manifestFacts = readAppManifestFacts(absRepo);
  const existingGate = readJson(path.join(absRepo, "gate.json"));
  const defaultBranch = git(absRepo, ["rev-parse", "--abbrev-ref", "HEAD"]) || "main";
  const capabilities = new Set(manifestFacts.capabilities);

  // Discover Cargo workspace roots (non-fixture Cargo.lock + [workspace] roots).
  const cargoLocks = files.filter((f) => f.endsWith("Cargo.lock") && !isFixture(f));
  const workspaceRoots = [];
  for (const lock of cargoLocks) {
    const dir = toPosix(path.dirname(lock));
    const manifestRel = dir === "." ? "Cargo.toml" : `${dir}/Cargo.toml`;
    if (!fileSet.has(manifestRel)) continue;
    const raw = readRepo(manifestRel) ?? "";
    const isWs = /^\[workspace\]/m.test(raw);
    const hasTauri = /\btauri-build\b/.test(raw) || files.some((f) => f.startsWith(dir === "." ? "src-tauri/tauri." : `${dir}/tauri.`));
    const isWindowsOnly = /(^|\/)(windows|winadmin)$/.test(dir);
    // QA harnesses: compiled here (lint + test --no-run), run against the installed app elsewhere.
    const isQa = /(^|\/)(qa-e2e|native-e2e|qa-steps|qa\/steps)$/.test(dir) || /-e2e$/.test(dir);
    const hasWasm = /\bwasm-bindgen\b/.test(raw) || /(^|\/)wasm$/.test(dir);
    workspaceRoots.push({
      id: dir === "." ? "root" : dir.replace(/\/src-tauri$/, "").replace(/[^a-zA-Z0-9]+/g, "-").replace(/^-|-$/g, "") || "root",
      dir,
      manifestRel,
      lockRel: lock,
      isWs,
      hasTauri,
      isWindowsOnly,
      isQa,
      hasWasm,
    });
  }

  if (workspaceRoots.length > 0) capabilities.add("rust-engine");
  if (workspaceRoots.some((w) => w.hasWasm)) capabilities.add("wasm");
  if (workspaceRoots.some((w) => w.isQa)) capabilities.add("e2e");
  if (files.some((f) => path.basename(f) === "Package.swift" && !isFixture(f))) capabilities.add("swift");
  if (files.some((f) => f.endsWith("go.mod") && !isFixture(f))) capabilities.add("go");

  // Tauri configs & asset checks (the checker reads `tauri.conf.json`; platform overrides are read too, after it).
  const tauriConfigs = [];
  const tauriFiles = files.filter((p) => path.basename(p).startsWith("tauri.") && p.endsWith(".json") && !isFixture(p))
    .sort((a, b) => (path.basename(a) === "tauri.conf.json" ? 0 : 1) - (path.basename(b) === "tauri.conf.json" ? 0 : 1) || a.localeCompare(b));
  for (const f of tauriFiles) {
    const doc = readJson(path.join(absRepo, f));
    if (!doc) continue;
    capabilities.add("tauri-desktop");
    const baseDir = path.posix.dirname(f);
    const frontendDist = doc.build?.frontendDist ?? doc.build?.distDir ?? null;
    let bundle = isTable(doc.bundle) ? doc.bundle : {};
    const resourceKeys = (b) => (Array.isArray(b.resources) ? b.resources : isTable(b.resources) ? Object.keys(b.resources) : []).filter((k) => typeof k === "string");
    if (!(Array.isArray(bundle.externalBin) && bundle.externalBin.length) && !resourceKeys(bundle).length && isTable(doc.tauri?.bundle)) bundle = doc.tauri.bundle;
    const externalBin = (Array.isArray(bundle.externalBin) ? bundle.externalBin : []).filter((k) => typeof k === "string");
    const resources = resourceKeys(bundle);
    // What the bundle names, from the config's folder, as the checker resolves it (a glob's literal head).
    const bundled = [
      ...externalBin.map((entry) => ({ kind: "externalBin", path: pjoin(baseDir, entry.split("*")[0]) })),
      ...resources.map((entry) => ({ kind: "resource", path: pjoin(baseDir, entry.split("*")[0]) })),
    ].filter((e) => !(e.path === ".." || e.path.startsWith("../")));
    const untracked = [];
    let frontendPath = null;
    if (frontendDist && !String(frontendDist).includes("://")) {
      frontendPath = pjoin(baseDir, frontendDist);
      if (!committed(frontendPath)) untracked.push({ kind: "frontendDist", path: frontendPath });
    }
    for (const e of bundled) if (!committed(e.path)) untracked.push({ kind: e.kind, path: e.path });
    tauriConfigs.push({ file: f, baseDir: toPosix(baseDir), frontendDist, frontendPath, externalBin, resources, bundled, untracked });
  }

  // Toolchains: every tracked pin (fixtures too, because the checker reads them all; sync rewrites only non-fixtures).
  const toolchains = files
    .filter((f) => path.basename(f) === "rust-toolchain.toml" || path.basename(f) === "rust-toolchain")
    .map((f) => {
      const raw = readRepo(f) ?? "";
      let parsed = {};
      try { parsed = parseToml(raw); } catch { /* ignore */ }
      const tc = parsed.toolchain ?? {};
      return {
        file: f,
        bare: path.basename(f) === "rust-toolchain",
        fixture: isFixture(f),
        raw,
        channel: tc.channel ?? null,
        components: Array.isArray(tc.components) ? tc.components : [],
        targets: Array.isArray(tc.targets) ? tc.targets : [],
      };
    });
  const hasRust = files.some((f) => path.posix.basename(f) === "Cargo.toml");

  // Cargo profile contract checks (Option B + P5) across all non-fixture Cargo.tomls
  const template = loadCargoProfileTemplate(CARGO_PROFILE_TEMPLATE);
  const profileFindings = [];
  for (const f of files.filter((p) => p.endsWith("Cargo.toml") && !isFixture(p))) {
    const raw = readRepo(f) ?? "";
    let parsed;
    try { parsed = parseToml(raw); } catch { continue; }
    const isRoot = Boolean(parsed.workspace) || cargoLocks.includes(toPosix(path.posix.join(path.dirname(f), "Cargo.lock")));
    if (!isRoot && !parsed.profile) continue;
    const issues = checkManifestProfiles(parsed, template, f);
    for (const iss of issues) profileFindings.push(iss);
  }

  // .cargo/config.toml checks (P0-2, P6)
  const cargoConfigFindings = [];
  for (const f of files.filter((p) => (p.endsWith(".cargo/config.toml") || p.endsWith(".cargo/config")) && !isFixture(p))) {
    const raw = readRepo(f) ?? "";
    if (/^\s*(?:rustflags|rustdocflags)\s*=|^\s*\[profile[.\]]/m.test(raw)) cargoConfigFindings.push({ file: f, rule: "cargo-rustflags", message: "sets rustflags, rustdocflags or a profile in .cargo/config.toml (breaks cross-app crate seeding; move link args to build.rs)" });
    if (RE_WRAPPER.test(raw)) cargoConfigFindings.push({ file: f, rule: "W1", message: "sets rustc-wrapper or sccache (gate owns compiler wrapper)" });
    if (/target-dir\s*=/m.test(raw)) cargoConfigFindings.push({ file: f, rule: "cargo-target-dir", message: "overrides target-dir (gate owns CARGO_TARGET_DIR)" });
  }

  // Rust sources: what each crate includes, watches and reads at build time (S1, S6, B1, B2), grouped by the crate that owns the file.
  const buildRsFindings = [];
  const crateFacts = new Map(); // crate -> { includes: [repo path], watches: [{ buildRs, target }], rustcEnv: Set }
  const factsOf = (crate) => {
    if (!crateFacts.has(crate)) crateFacts.set(crate, { includes: [], watches: [], rustcEnv: new Set() });
    return crateFacts.get(crate);
  };
  const envReads = []; // { name, file, crate }
  for (const f of files.filter((p) => p.endsWith(".rs"))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    const crate = ownerOf(f, fileSet);
    const base = path.posix.basename(f);
    const facts = factsOf(crate);
    for (const m of raw.matchAll(RE_INCLUDED)) facts.includes.push(pjoin(path.posix.dirname(f), m[1]));
    for (const m of raw.matchAll(RE_COMPILE_ENV)) envReads.push({ name: m[1], file: f, crate });
    if (base !== "build.rs") continue;
    for (const m of raw.matchAll(RE_RUSTC_ENV)) facts.rustcEnv.add(m[1]);
    for (const m of raw.matchAll(RE_SCRIPT_ENV)) envReads.push({ name: m[1] ?? m[2], file: f, crate });
    const consts = new Map();
    for (const m of raw.matchAll(RE_STR_CONST)) consts.set(m[1], m[2]);
    for (const m of raw.matchAll(RE_RERUN)) {
      let watched = m[1];
      if (watched.startsWith("{")) { // a constant of the script's (ViewRight's ACTIVE_DEV_CONFIG)
        watched = consts.get(watched.slice(1, -1)) ?? "";
        if (!watched) continue;
      }
      const target = pjoin(path.posix.dirname(f), watched);
      if (target === ".git" || target.startsWith(".git/")) continue; // B1's
      facts.watches.push({ buildRs: f, target });
    }
    if (isFixture(f)) continue;
    if (RE_WATCHES_GIT.test(raw)) {
      buildRsFindings.push({ file: f, rule: "B1", message: "build.rs queries git, embeds the commit or watches .git (forces recompile on every commit)" });
    }
    if (/provision_runtime|http_get|Invoke-WebRequest/.test(raw) || RE_FETCHES.test(raw)) {
      buildRsFindings.push({ file: f, rule: "B2-network", message: "build.rs downloads or performs network provisioning (a build reads only the commit and its locked dependencies)" });
    }
    if (RE_WRITES_FILES.test(raw) && !raw.includes("OUT_DIR")) {
      buildRsFindings.push({ file: f, rule: "B2-writes-source", message: "build.rs writes files and never names OUT_DIR: it writes into the source" });
    }
  }

  const envVarsFound = new Map();
  const recordEnv = (name, file, kind) => {
    if (!envVarsFound.has(name)) envVarsFound.set(name, { name, classification: kind, files: [] });
    const entry = envVarsFound.get(name);
    if (!entry.files.includes(file) && entry.files.length < 5) entry.files.push(file);
  };
  for (const e of envReads) {
    if (isFixture(e.file)) continue;
    const kind = classifyBuildEnv(e.name);
    if (kind === "builtin" || CARGO_SETS.test(e.name) || crateFacts.get(e.crate)?.rustcEnv.has(e.name)) continue;
    recordEnv(e.name, e.file, kind);
  }
  for (const f of files.filter((p) => /\.(?:ts|tsx|js|mjs)$/.test(p) && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    for (const m of raw.matchAll(/import\.meta\.env\.([A-Z0-9_]+)/g)) {
      const kind = classifyBuildEnv(m[1]);
      if (kind !== "builtin") recordEnv(m[1], f, kind);
    }
  }

  // R3 (nothing names Cargo's own build folder) is gate-standard's: the sync does not repeat it.

  // Dead package.json entry doors
  const doorFindings = [];
  for (const f of files.filter((p) => path.basename(p) === "package.json" && !isFixture(p) && p.split("/").length <= 3)) {
    const pkg = readJson(path.join(absRepo, f));
    for (const [k, v] of Object.entries(pkg?.scripts ?? {})) {
      if (typeof v !== "string") continue;
      if (/\brightkit-host-gate\b|\brustright\s+cargo\b/.test(v)) {
        doorFindings.push({ file: f, script: k, cmd: v, rule: "I1-dead-door" });
      }
    }
  }

  // Workflows (C1/C2/W1): what starts a workflow is read as the checker reads it.
  const workflows = files.filter((p) => p.startsWith(".github/workflows/") && /\.(?:yml|yaml)$/.test(p));
  const ciWorkflow = typeof existingGate?.ci?.workflow === "string" ? existingGate.ci.workflow : manifestFacts.ciWorkflow;
  const workflowFindings = [];
  for (const wf of workflows) {
    const raw = readRepo(wf) ?? "";
    if (RE_WRAPPER.test(raw)) workflowFindings.push({ file: wf, rule: "W1-sccache", message: "uses sccache or a compiler wrapper (gate owns compiler wrapper)" });
    const { on, inputs } = workflowTriggers(raw);
    if (ciWorkflow && wf === `.github/workflows/${ciWorkflow}`) {
      const others = [...on].filter((t) => t !== "workflow_dispatch").sort();
      if (!on.has("workflow_dispatch") || others.length) {
        workflowFindings.push({ file: wf, rule: "C1-trigger", message: `is started by ${others.join(", ") || "nothing"}: the gate's \`--to ci\` is the only thing that starts CI (workflow_dispatch only; no push, pull_request or schedule)` });
      }
      const missing = CI_INPUTS.filter((i) => !inputs.has(i));
      if (missing.length) workflowFindings.push({ file: wf, rule: "C1-inputs", message: `does not take the inputs the gate sends: ${missing.join(", ")}` });
    } else if (RE_COMPILES.test(raw)) {
      const others = [...on].filter((t) => t !== "workflow_dispatch" && t !== "workflow_call").sort();
      if (others.length) workflowFindings.push({ file: wf, rule: "C2-trigger", message: `compiles and is started by ${others.join(", ")}: every compile goes through the gate (workflow_dispatch only)` });
    }
  }
  if (ciWorkflow && !fileSet.has(`.github/workflows/${ciWorkflow}`)) {
    workflowFindings.push({ file: "gate.json", rule: "C1-missing", message: `names the workflow ${ciWorkflow}, and .github/workflows/${ciWorkflow} is not committed` });
  }

  if (workspaceRoots.length === 0 && fileSet.has("package.json")) capabilities.add("web");

  return {
    repo: absRepo,
    name: path.basename(absRepo),
    defaultBranch,
    standardVersion: STANDARD_VERSION,
    capabilities: [...capabilities].sort(),
    manifestFacts,
    files,
    fileSet,
    treePaths,
    readRepo,
    crateFacts,
    workspaceRoots,
    tauriConfigs,
    toolchains,
    hasRust,
    profileFindings,
    cargoConfigFindings,
    buildRsFindings,
    envVars: [...envVarsFound.values()].sort((a, b) => a.name.localeCompare(b.name)),
    doorFindings,
    workflows,
    workflowFindings,
  };
}

// The keys under a workflow's top-level `on:` and the inputs it takes (a port of gate-standard's triggers()).
export function workflowTriggers(text) {
  const on = new Set();
  const inputs = new Set();
  let inside = false;
  for (const raw of String(text).split("\n")) {
    const line = raw.replace(/\r+$/, "");
    const trimmed = line.trim();
    if (trimmed === "" || trimmed.startsWith("#")) continue;
    const depth = line.length - line.replace(/^[ \t]+/, "").length;
    const key = trimmed.replace(/:+$/, "").replace(/^['"]+|['"]+$/g, "");
    const isKey = line.replace(/[ \t]+$/, "").endsWith(":");
    if (depth === 0) {
      const i = line.indexOf(":");
      const first = (i >= 0 ? line.slice(0, i) : line).replace(/^['" ]+|['" ]+$/g, "");
      const rest = i >= 0 ? line.slice(i + 1) : "";
      inside = first === "on" || first === "true";
      if (inside && rest.trim() !== "") for (const w of rest.match(/[a-z_]+/g) ?? []) on.add(w);
    } else if (inside && isKey && depth === 2) on.add(key);
    else if (inside && isKey && depth === 6) inputs.add(key);
  }
  return { on, inputs };
}

// Render the Option B [profile.release] inside a Cargo.toml without clobbering comments or other tables: exactly
// `strip = "symbols"` (and `panic = "unwind"` only where it already is); every other key and every other profile table goes.
export function normalizeCargoProfilesText(raw, { ensureRelease = true } = {}) {
  const crlf = raw.includes("\r\n");
  const lines = raw.split(/\r?\n/);
  const out = [];
  let mode = "keep"; // keep | release | drop
  let sawRelease = false;
  let hasPanic = false;
  let releaseComments = [];
  const flushRelease = () => {
    out.push("[profile.release]");
    if (hasPanic) out.push('panic = "unwind"');
    out.push('strip = "symbols"');
    out.push(...releaseComments);
    out.push("");
    hasPanic = false;
    releaseComments = [];
  };
  for (const line of lines) {
    const trimmed = line.trim();
    if (/^\[/.test(trimmed)) {
      if (mode === "release") flushRelease();
      const header = /^\[profile\.([^\]]+)\]\s*$/.exec(trimmed);
      if (header && header[1] === "release") { mode = "release"; sawRelease = true; continue; }
      if (header || /^\[profile\]\s*$/.test(trimmed)) { mode = "drop"; continue; }
      mode = "keep";
      out.push(line);
      continue;
    }
    if (mode === "release") {
      if (/^panic\s*=\s*"unwind"\s*(?:#.*)?$/.test(trimmed)) hasPanic = true;
      else if (trimmed.startsWith("#")) releaseComments.push(line);
      continue;
    }
    if (mode === "drop") continue;
    out.push(line);
  }
  if (mode === "release") flushRelease();
  if (!sawRelease && ensureRelease) {
    while (out.length && out[out.length - 1].trim() === "") out.pop();
    if (out.length) out.push("");
    hasPanic = false;
    releaseComments = [];
    flushRelease();
  }
  const text = `${out.join("\n").replace(/\n{3,}/g, "\n\n").trimEnd()}\n`;
  return crlf ? text.replace(/\n/g, "\r\n") : text;
}

// Frontend files a Tauri setup step reads (relative to the frontend folder), and the ones `pnpm install` reads.
const FRONTEND_FILE = /^(?:package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|\.npmrc|tsconfig(?:\.[\w-]+)?\.json|vite\.config\.[cm]?[jt]s|[^/]+\.html)$/;
const INSTALL_FILE = /^(?:package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|\.npmrc)$/;

// The root rust-toolchain.toml carries the profile and targets the app declares; nested ones stay canonical.
export function toolchainTomlFor(rel, toolchain = { profile: null, targets: [] }) {
  if (rel !== "rust-toolchain.toml") return CANONICAL_TOOLCHAIN_TOML;
  return [
    "[toolchain]",
    `channel = "${CANONICAL_RUST_CHANNEL}"`,
    ...(toolchain.profile ? [`profile = "${toolchain.profile}"`] : []),
    `components = [${CANONICAL_RUST_COMPONENTS.map((c) => JSON.stringify(c)).join(", ")}]`,
    ...(toolchain.targets.length ? [`targets = [${toolchain.targets.map((t) => JSON.stringify(t)).join(", ")}]`] : []),
  ].join("\n") + "\n";
}

const stepCmd = (step) => (typeof step === "string" ? step : String(step?.cmd ?? ""));

// Render canonical `gate.json` for a discovered repository.
// The `dest` of every sidecar a release config stages (JSON, or the legacy module read as text, never run).
function sidecarDests(info, cfgRel) {
  const raw = info.readRepo(cfgRel) ?? "";
  const out = [];
  if (cfgRel.endsWith(".json")) {
    try { for (const s of JSON.parse(raw.replace(/^\uFEFF/, "")).sidecars ?? []) if (typeof s?.dest === "string") out.push(s.dest); } catch { /* ignore */ }
    return out;
  }
  for (const m of raw.matchAll(/\bsidecars\s*:\s*\[/g)) {
    let depth = 1;
    let i = m.index + m[0].length;
    const from = i;
    for (; i < raw.length && depth > 0; i += 1) depth += raw[i] === "[" ? 1 : raw[i] === "]" ? -1 : 0;
    for (const d of raw.slice(from, i).matchAll(/\bdest\s*:\s*["'`]([^"'`$]+)["'`]/g)) out.push(d[1]);
  }
  return out;
}

export function renderGateJson(info, { includeStandardFloor = false } = {}) {
  const existing = readJson(path.join(info.repo, "gate.json"));
  const excludeSet = new Set(info.manifestFacts.excludeWorkspaces);
  const activeWs = info.workspaceRoots.filter((w) => !excludeSet.has(w.dir) && !excludeSet.has(w.id));

  const checks = [];
  if (includeStandardFloor) checks.push({ id: "standard", standard: true });

  const workspaces = [];
  const closureWarnings = [];
  const findings = []; // blockers the render itself knows: { rule, file, message }
  const inline = []; // every compile command the step list carries (a variable a command sets is declared)
  for (const ws of activeWs) {
    const closure = crateClosure(info, ws);
    closureWarnings.push(...closure.warnings);
    const { hasLib, hasDocLib } = packageFacts(info, ws, closure);
    const ov = info.manifestFacts.workspaceOverrides[ws.id] ?? {};

    // The workspace's own Cargo reads: its crates, and the root files every Cargo run in it reads.
    const cargoReads = new Set(closure.needs);
    if (ws.dir !== ".") cargoReads.add(ws.dir);
    else for (const f of ["Cargo.toml", "Cargo.lock"]) if (info.fileSet.has(f)) cargoReads.add(f);
    cargoReads.add("rust-toolchain.toml");
    for (const cand of ["clippy.toml", pjoin(ws.dir, "rust-toolchain.toml")]) if (info.fileSet.has(cand)) cargoReads.add(cand);
    // `cargo fmt` reads the crates' sources, rustfmt's config and the pin, nothing a build includes or a check adds (S1).
    const fmtReads = new Set(cargoReads);
    for (const cand of ["rustfmt.toml", ".rustfmt.toml", pjoin(ws.dir, "rustfmt.toml"), pjoin(ws.dir, ".rustfmt.toml")]) if (info.fileSet.has(cand)) fmtReads.add(cand);
    fmtReads.delete("clippy.toml");

    // The Tauri config the workspace compiles: owned by one of its crates (or, failing that, sitting in or just below its folder).
    const confsHere = info.tauriConfigs.filter((t) => closure.crates.includes(ownerOf(t.file, info.fileSet)));
    const matchingTauri = confsHere[0] ?? info.tauriConfigs.find((t) => t.baseDir === ws.dir || t.baseDir === (ws.dir === "." ? "src-tauri" : `${ws.dir}/src-tauri`));
    const tauriHere = confsHere.length ? confsHere : matchingTauri ? [matchingTauri] : [];

    // Setup: build the Tauri frontend when the commit does not have it.
    const setup = [];
    const wsReads = new Set();
    if (matchingTauri && matchingTauri.frontendPath && matchingTauri.untracked.some((u) => u.kind === "frontendDist")) {
      const feRootRel = toPosix(path.posix.normalize(path.posix.join(matchingTauri.baseDir, "..")));
      const fePrefix = feRootRel === "." ? "" : `${feRootRel}/`;
      const relToWs = toPosix(path.posix.relative(ws.dir === "." ? "." : ws.dir, feRootRel));
      const pnpmDirFlag = relToWs === "." ? "" : `--dir ${relToWs} `;
      const feReads = info.files.filter((f) => f.startsWith(fePrefix) && FRONTEND_FILE.test(f.slice(fePrefix.length)));
      // The frontend bundles its legal texts (@rightkit/legal: legal/legal-manifest.json, legal/*.md) and generated contracts.
      for (const d of ["src", "public", "legal", "shared"]) if (info.files.some((f) => f.startsWith(`${fePrefix}${d}/`))) feReads.push(`${fePrefix}${d}`);
      feReads.sort();
      for (const r of feReads) wsReads.add(r);
      const distRelToWs = toPosix(path.posix.relative(ws.dir === "." ? "." : ws.dir, matchingTauri.frontendPath));
      // Setup outputs are from the workspace folder and may sit above it (a Tauri frontend above src-tauri, gate G2),
      // never outside the repository.
      const inRepo = (p) => !toPosix(path.posix.normalize(path.posix.join(ws.dir, p))).split("/").includes("..");
      const nm = relToWs === "." ? "node_modules" : `${relToWs}/node_modules`;
      setup.push({
        cmd: `pnpm ${pnpmDirFlag}install --frozen-lockfile`.trim(),
        reads: feReads.filter((r) => INSTALL_FILE.test(r.slice(fePrefix.length))),
        ...(inRepo(nm) ? { outputs: [nm] } : {}),
      });
      setup.push({
        cmd: `pnpm ${pnpmDirFlag}exec vite build`.trim(),
        reads: feReads.length ? feReads : [feRootRel === "." ? "src" : feRootRel],
        ...(inRepo(distRelToWs) ? { outputs: [distRelToWs] } : {}),
      });
    }
    // What the setup steps make, from the repository's root.
    const made = setup.flatMap((s) => (s.outputs ?? []).map((o) => pjoin(ws.dir, o)));
    const covered = (p) => coveredBy(p, [...cargoReads, ...wsReads, ...made]);

    // M2: files `include_str!`/`include_bytes!` name, and paths a build script watches, in every crate compiled here.
    for (const crate of closure.crates) {
      const facts = info.crateFacts.get(crate);
      if (!facts) continue;
      for (const target of facts.includes) cargoReads.add(target);
      for (const w of facts.watches) {
        if (info.treePaths.has(w.target) || coveredBy(w.target, made)) cargoReads.add(w.target);
        else findings.push({ rule: "B2-missing-watch", file: w.buildRs, message: `build.rs watches ${w.target}, which the commit does not have and no setup step makes: the crate compiles again on every build` });
      }
    }
    for (const extra of Array.isArray(info.manifestFacts.extraReads[ws.id]) ? info.manifestFacts.extraReads[ws.id] : []) cargoReads.add(extra);
    if (info.manifestFacts.sidecar) cargoReads.add(info.manifestFacts.sidecar);
    checks.push({
      id: `fmt-${ws.id}`,
      dir: ws.dir,
      reads: collapseReads(fmtReads),
      cmd: "cargo fmt --all -- --check",
    });
    checks.push({
      id: `lock-${ws.id}`,
      dir: ws.dir,
      reads: [pjoin(ws.dir, "Cargo.toml"), pjoin(ws.dir, "Cargo.lock")].sort(),
      cmd: "cargo metadata --locked --offline --no-deps",
    });
    for (const r of cargoReads) wsReads.add(r);

    // The frontend (committed, or made by setup above) and the bundled files the commit has.
    const missingBundle = [];
    for (const conf of tauriHere) {
      if (conf.frontendPath && !conf.untracked.some((u) => u.kind === "frontendDist")) wsReads.add(conf.frontendPath);
      else if (conf.frontendPath && conf !== matchingTauri && !covered(conf.frontendPath)) {
        findings.push({ rule: "S3-frontend", file: conf.file, message: `builds the frontend ${conf.frontendPath}, which the commit does not have and no setup step makes` });
      }
      for (const e of conf.bundled) {
        if (info.treePaths.has(e.path)) wsReads.add(e.path);
        else if (!coveredBy(e.path, made)) missingBundle.push({ ...e, file: conf.file });
      }
    }
    // The release config a Tauri workspace stages and packages with.
    let releaseCfgRel = null;
    if (matchingTauri) {
      const feRootRel = toPosix(path.posix.normalize(path.posix.join(matchingTauri.baseDir, "..")));
      const fePrefix = feRootRel === "." ? "" : `${feRootRel}/`;
      for (const cand of [`${fePrefix}right-release.config.mjs`, `${fePrefix}right-release.config.json`, "right-release.config.mjs", "right-release.config.json"]) {
        if (info.fileSet.has(cand)) { releaseCfgRel = cand; break; }
      }
      if (releaseCfgRel) wsReads.add(releaseCfgRel);
    }
    // A sidecar the release config stages into a bundled folder the commit does not have is made by the package step (S3).
    if (releaseCfgRel) {
      for (const dest of sidecarDests(info, releaseCfgRel)) {
        const abs = pjoin(path.posix.dirname(releaseCfgRel), dest);
        const holder = tauriHere.flatMap((conf) => conf.bundled.map((e) => ({ ...e, file: conf.file }))).find((e) => under(abs, e.path));
        if (holder && !info.treePaths.has(abs) && !missingBundle.some((m) => under(abs, m.path) || under(m.path, abs))) missingBundle.push({ kind: "sidecar", path: abs, file: holder.file });
      }
    }
    // M1 (LANES 11 Dec): every Tauri workspace clears externalBin and resources in b, build and tests, whether or not the commit has them.
    const clear = tauriHere.length > 0;

    const feRootRelForCmd = matchingTauri ? toPosix(path.posix.normalize(path.posix.join(matchingTauri.baseDir, ".."))) : ".";
    const relFeFromWs = toPosix(path.posix.relative(ws.dir === "." ? "." : ws.dir, feRootRelForCmd));
    const pnpmPrefix = relFeFromWs === "." ? "pnpm exec" : `pnpm --dir ${relFeFromWs} exec`;
    // `pnpm --dir <frontend> exec` runs in the frontend folder, so the config path is relative to it.
    const cfgName = releaseCfgRel ? toPosix(path.posix.relative(feRootRelForCmd, releaseCfgRel)) || path.posix.basename(releaseCfgRel) : null;
    if (missingBundle.length > 0 && !cfgName) {
      for (const m of missingBundle) findings.push({ rule: "I19-tauri-asset", file: m.file, message: `untracked Tauri ${m.kind} ${m.path} must be staged by a package step (needs a right-release config) before the desktop is packaged` });
    }

    // M1: every command of a Tauri workspace clears the bundle, per system.
    const wsSystems = Array.isArray(ov.systems) && ov.systems.length ? ov.systems : ws.isWindowsOnly ? ["windows"] : null;
    const variants = [
      { systems: ["windows"], wrap: (c) => `set TAURI_CONFIG=${TAURI_CLEAR_CONFIG}&& ${c}` },
      { systems: ["macos", "linux"], wrap: (c) => `TAURI_CONFIG='${TAURI_CLEAR_CONFIG}' ${c}` },
    ];
    const emit = (step) => {
      if (!clear || /TAURI_CONFIG/.test(stepCmd(step))) return [step];
      const obj = typeof step === "string" ? { cmd: step } : step;
      const rows = [];
      for (const v of variants) {
        let sys = v.systems;
        if (Array.isArray(obj.systems)) sys = sys.filter((s) => obj.systems.includes(s));
        if (wsSystems) sys = sys.filter((s) => wsSystems.includes(s));
        if (sys.length) rows.push({ ...obj, cmd: v.wrap(obj.cmd), systems: sys });
      }
      return rows;
    };

    const features = Array.isArray(ov.features) && ov.features.length ? ` --features ${ov.features.join(",")}` : "";
    const cargo = (sub, rest) => `cargo ${sub} --workspace${features} ${rest}`;
    const onePass = ov.onePass === true;
    const feDir = matchingTauri ? (feRootRelForCmd === "." ? "" : `${feRootRelForCmd}/`) : null;
    const fePkg = feDir === null ? null : readJson(path.join(info.repo, `${feDir}package.json`));
    const hasTs = Boolean(fePkg && (fePkg.devDependencies?.typescript || fePkg.dependencies?.typescript) && info.fileSet.has(`${feDir}tsconfig.json`));
    const libFlag = hasLib ? " --lib" : "";

    // M6: a compile never carries --all-features; the named features of the workspace come from the app's overrides.
    const keepNamed = (step, where) => {
      if (/--all-features\b/.test(stepCmd(step))) {
        findings.push({ rule: "P4-all-features", file: "right-release.standard.json", message: `workspace ${ws.id}: ${where} step ${JSON.stringify(stepCmd(step))} compiles with --all-features: name the features in workspaces.${ws.id}.features` });
        return false;
      }
      return true;
    };
    const extraB = (Array.isArray(ov.extraB) ? ov.extraB : []).filter((s) => keepNamed(s, "extraB"));
    if (onePass && extraB.some((s) => /\bcargo\s+clippy\b/.test(stepCmd(s)))) {
      findings.push({ rule: "S7-one-pass", file: "right-release.standard.json", message: `workspace ${ws.id}: onePass lints while it compiles, and an extraB clippy step lints the same crates again` });
    }

    const bRaw = [];
    if (hasTs) bRaw.push(`${pnpmPrefix} tsc --noEmit`);
    if (!onePass) bRaw.push(cargo("clippy", "--all-targets --locked --release -- -D warnings"));
    bRaw.push(...extraB);
    if (!ws.isQa) bRaw.push(cargo("test", `--locked --release --no-run${libFlag} --bins --tests`));
    else bRaw.push(cargo("test", "--locked --release --no-run"));
    if (!ws.isQa && hasDocLib) bRaw.push(cargo("test", "--locked --release --doc"));
    const bSteps = bRaw.flatMap(emit);
    const buildSteps = emit(cargo("build", "--locked --release"));
    const testSteps = ws.isQa ? [] : emit(cargo("test", `--locked --release --no-fail-fast${libFlag} --bins --tests`));

    // Package: stage the sidecars the commit lacks, then package, then whatever the app adds (M1: out of `b`).
    const pkgSteps = [];
    if (matchingTauri && cfgName) {
      if (missingBundle.length > 0) {
        pkgSteps.push({ cmd: `${pnpmPrefix} right-release stage-sidecar --config ${cfgName} --target x86_64-pc-windows-msvc`, systems: ["windows"] });
        pkgSteps.push({ cmd: `${pnpmPrefix} right-release stage-sidecar --config ${cfgName} --target aarch64-apple-darwin`, systems: ["macos"] });
      }
      pkgSteps.push({ cmd: `${pnpmPrefix} right-release package --config ${cfgName} --platform win`, systems: ["windows"] });
      pkgSteps.push({ cmd: `${pnpmPrefix} right-release package --config ${cfgName} --platform mac`, systems: ["macos"] });
    }
    pkgSteps.push(...(Array.isArray(ov.extraPackage) ? ov.extraPackage : []).filter((s) => keepNamed(s, "extraPackage")));

    inline.push(...bSteps, ...buildSteps, ...testSteps);
    workspaces.push({
      id: ws.id,
      dir: ws.dir,
      reads: collapseReads(wsReads),
      ...(wsSystems ? { systems: wsSystems } : {}),
      ...(onePass ? { one_pass: true } : {}),
      ...(setup.length ? { setup } : {}),
      b: bSteps,
      build: buildSteps,
      ...(pkgSteps.length ? { package: pkgSteps } : {}),
      tests: testSteps,
    });
  }

  // Preserve app-specific Class A checks (e.g. audit, deny, openapi, contract checks) while replacing fmt/lock checks.
  if (Array.isArray(existing?.checks)) {
    const generatedIds = new Set(checks.map((c) => c.id));
    for (const c of existing.checks) {
      if (!c || c.standard || generatedIds.has(c.id)) continue;
      if (/^fmt-|-format$|^lock-/.test(String(c.id ?? ""))) continue;
      if (/\bpnpm\s+install\b/.test(String(c.cmd ?? ""))) continue; // heavy installs belong in setup, not Class A
      if (c.id === "core-tests") continue; // 20-min test suite belongs outside Class A
      checks.push(c);
    }
  }

  // Preserve the app's hand-made workspaces: an existing entry whose id the generator does not produce stays verbatim.
  if (Array.isArray(existing?.workspaces)) {
    const produced = new Set(workspaces.map((w) => w.id));
    const producedDirs = new Map(workspaces.map((w) => [clean(w.dir), w.id]));
    for (const w of existing.workspaces) {
      if (!isTable(w) || produced.has(w.id)) continue;
      workspaces.push(w);
      const same = typeof w.dir === "string" ? producedDirs.get(clean(w.dir)) : undefined;
      if (same) findings.push({ rule: "G1-duplicate-dir", file: "gate.json", message: `kept workspace ${w.id} shares its folder ${w.dir} with the generated workspace ${same}: the folder would compile twice` });
      inline.push(...["b", "build", "tests"].flatMap((k) => (Array.isArray(w[k]) ? w[k] : [])));
    }
  }

  // Safe build-time env vars (NEVER auto-include secret-classified vars!)
  const envAllowed = new Set(info.manifestFacts.envAllow);
  const safeEnv = [...envAllowed].filter((n) => classifyBuildEnv(n) !== "secret").sort();

  const fps = info.manifestFacts.fingerprints.length ? info.manifestFacts.fingerprints : (Array.isArray(existing?.fingerprints) ? existing.fingerprints : []);
  const out = {
    ...(fps.length ? { fingerprints: fps } : {}),
    ...(safeEnv.length ? { env: safeEnv } : {}),
    checks,
    ...(workspaces.length ? { workspaces } : {}),
  };

  if (existing?.ci) out.ci = existing.ci;
  else if (info.manifestFacts.ciWorkflow) out.ci = { workflow: info.manifestFacts.ciWorkflow, ref: info.defaultBranch };

  return { gateJson: out, text: `${JSON.stringify(out, null, 2)}\n`, closureWarnings, findings, inlineCommands: inline.map(stepCmd) };
}

// Every compile command of a step list's workspaces that names --all-features (P4).
function allFeaturesFindings(gate, source) {
  const found = [];
  for (const w of Array.isArray(gate?.workspaces) ? gate.workspaces : []) {
    for (const stage of ["b", "build", "package", "tests"]) {
      for (const step of Array.isArray(w?.[stage]) ? w[stage] : []) {
        const cmd = stepCmd(step);
        if (/--all-features\b/.test(cmd)) found.push({ rule: "P4-all-features", file: "gate.json", message: `workspace ${w.id}: ${JSON.stringify(cmd)} compiles with --all-features: name the features (${source})` });
      }
    }
  }
  return found;
}

// Whether a rust-toolchain.toml text breaks P2, read as gate-standard reads it (channel, then the components list).
function pinProblem(text) {
  const channel = /^\s*channel\s*=\s*"([^"]*)"/m.exec(text)?.[1] ?? "";
  const listed = /^\s*components\s*=\s*\[([^\]]*)\]/m.exec(text)?.[1] ?? "";
  return channel !== CANONICAL_RUST_CHANNEL || !listed.includes('"rustfmt"') || !listed.includes('"clippy"');
}

// Compute full sync plan without touching disk.
export function planRepoSync(repo, { includeStandardFloor = false, syncGate = true, syncDoors = false } = {}) {
  const info = discoverRepo(repo);
  const actions = [];
  const blockers = [];
  const existingGate = readJson(path.join(info.repo, "gate.json"));

  // The step list the sync leaves behind: it says which Cargo roots are compiled (Option B scope).
  let rendered = null;
  if (syncGate && info.workspaceRoots.length > 0) rendered = renderGateJson(info, { includeStandardFloor });
  const finalGate = rendered?.gateJson ?? existingGate;

  // 1. rust-toolchain.toml: exactly channel and components, in every repository with Rust (P2)
  if (info.hasRust) {
    // The root file always exists after sync: it carries the app's declared profile and targets.
    const tcTargets = [...new Set(["rust-toolchain.toml", ...info.toolchains.filter((t) => !t.bare && !t.fixture).map((t) => t.file)])];
    for (const rel of tcTargets) {
      const want = toolchainTomlFor(rel, info.manifestFacts.toolchain);
      const current = readText(path.join(info.repo, rel));
      if (current !== want) {
        actions.push({ file: rel, kind: current === null ? "create" : "update", reason: `pin Rust ${CANONICAL_RUST_CHANNEL} with rustfmt+clippy and only the targets the app declares`, content: want });
      }
    }
    for (const t of info.toolchains) {
      if (t.bare) blockers.push({ rule: "P2", file: t.file, message: "a bare rust-toolchain file: the pin is rust-toolchain.toml, which names the components too; delete this file" });
      else if (t.fixture && pinProblem(t.raw)) {
        blockers.push({ rule: "P2-fixture", file: t.file, message: `sync leaves fixture files alone, but gate-standard reads every committed rust-toolchain.toml: pin ${CANONICAL_RUST_CHANNEL} with rustfmt and clippy here by hand` });
      }
    }
  }

  // 2. Option B: [profile.release] is exactly strip = "symbols" in every Cargo root the step list compiles; no other profile table.
  const compiled = compiledCargoRoots(finalGate?.workspaces, info.fileSet, info.readRepo);
  const profileTargets = new Map();
  for (const rel of compiled) profileTargets.set(rel, true);
  for (const f of info.profileFindings) {
    if (profileTargets.has(f.file) || (f.rule !== "profile-extra" && f.rule !== "retired-profile")) continue;
    profileTargets.set(f.file, false); // not compiled: drop the forbidden tables, add none
  }
  for (const [rel, ensureRelease] of [...profileTargets].sort(([a], [b]) => a.localeCompare(b))) {
    const current = readText(path.join(info.repo, rel)) ?? "";
    const next = normalizeCargoProfilesText(current, { ensureRelease });
    if (next !== current) {
      actions.push({ file: rel, kind: "update", reason: 'normalize [profile.*] to Option B: [profile.release] with strip = "symbols" only', content: next });
    }
  }

  // 3. gate.json
  if (rendered) {
    for (const w of rendered.closureWarnings) blockers.push({ rule: "G1-closure", message: w });
    for (const f of rendered.findings) blockers.push(f);
    const current = readText(path.join(info.repo, "gate.json"));
    if (current !== rendered.text) {
      actions.push({ file: "gate.json", kind: current === null ? "create" : "update", reason: "sync canonical gate.json (reads closure, setup outputs, TAURI_CONFIG, S4/S5/S7/K7)", content: rendered.text });
    }
  }

  // 4. Optional package.json door script sync (R1-R3)
  if (syncDoors && info.doorFindings.length > 0) {
    const byFile = new Map();
    for (const d of info.doorFindings) {
      if (!byFile.has(d.file)) byFile.set(d.file, []);
      byFile.get(d.file).push(d);
    }
    for (const [rel, items] of byFile.entries()) {
      const pkg = readJson(path.join(info.repo, rel));
      if (!pkg?.scripts) continue;
      let changed = false;
      for (const item of items) {
        if (/--to\s+check\b/.test(item.cmd)) { pkg.scripts[item.script] = "rightkit-gate --to check"; changed = true; }
        else if (/--to\s+(?:compile|test)\b|rustright\s+cargo\s+test/.test(item.cmd)) { pkg.scripts[item.script] = "rightkit-gate --to compile"; changed = true; }
        else if (/--to\s+ci\b/.test(item.cmd)) { pkg.scripts[item.script] = "rightkit-gate --to ci"; changed = true; }
      }
      if (changed) {
        actions.push({ file: rel, kind: "update", reason: "migrate dead door scripts to rightkit-gate (--to check/compile/ci)", content: `${JSON.stringify(pkg, null, 2)}\n` });
      }
    }
  }

  // P4 (M6): a compile with --all-features is refused, in the step list on disk and in the one the sync leaves.
  const seenAll = new Set();
  for (const f of [...allFeaturesFindings(existingGate, "existing gate.json"), ...allFeaturesFindings(rendered?.gateJson, "kept in gate.json")]) {
    const key = `${f.message.replace(/ \([^)]*\)$/, "")}`;
    if (seenAll.has(key)) continue;
    seenAll.add(key);
    blockers.push(f);
  }

  // Manual code / security blockers that sync cannot auto-rewrite safely
  for (const f of info.cargoConfigFindings) blockers.push({ rule: f.rule, file: f.file, message: f.message });
  for (const f of info.buildRsFindings) blockers.push({ rule: f.rule, file: f.file, message: f.message });
  for (const f of info.workflowFindings) blockers.push({ rule: f.rule, file: f.file, message: f.message });
  const inlineText = (rendered?.inlineCommands ?? []).join("\n");
  for (const ev of info.envVars) {
    if (ev.classification === "secret") {
      blockers.push({ rule: "P0-4-secret-env", file: ev.files[0], message: `secret-like build-time env var ${ev.name} requires security classification before declaring (read it at runtime only)` });
    } else if (!info.manifestFacts.envAllow.includes(ev.name) && !inlineText.includes(`${ev.name}=`)) {
      blockers.push({ rule: "I20-undeclared-env", file: ev.files[0], message: `undeclared build-time env var ${ev.name} (classify and add to right-release.config standard.env)` });
    }
  }

  const unique = [];
  const said = new Set();
  for (const b of blockers) {
    const key = `${b.rule}|${b.file ?? ""}|${b.message}`;
    if (!said.has(key)) { said.add(key); unique.push(b); }
  }
  return { info, actions, blockers: unique, clean: actions.length === 0 && unique.length === 0 };
}

export function applyRepoSync(plan) {
  const written = [];
  for (const action of plan.actions) {
    const dest = path.join(plan.info.repo, action.file);
    fs.mkdirSync(path.dirname(dest), { recursive: true });
    fs.writeFileSync(dest, action.content, "utf8");
    written.push(action.file);
  }
  return written;
}
