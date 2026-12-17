// Canonical RightKit application plumbing generator & drift checker (`right-release sync`).
// Pure zero-compile Node/ESM (P1-7: no bootstrap cycle). Reads app-owned facts from existing
// `right-release.config.*`, Cargo manifests, Tauri configs, and build scripts; renders or verifies
// standardized `gate.json`, `rust-toolchain.toml`, canonical K7 `[profile.release]` tables,
// `.cargo/config.toml` hygiene, and `package.json` door scripts without overwriting app-owned config.
//
// A workspace's `reads` mirror what `rustright/qualification-gate/src/standard/inputs.go` reads: the crates the
// workspace compiles (its Cargo root, that root's members, every crate they reach by `path`), every file
// `include_str!`/`include_bytes!` names, every path a build script watches, and a Tauri app's frontend and bundled
// files. Nothing here runs Cargo: the closure is read from the committed manifests, so the output is the same on
// every machine.

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { loadTomlParse } from "./toml-parser.mjs";
import { parseJsonc, tsconfigReach } from "./gate/tsconfig-reach.mjs";
import { TYPECHECK_PATH } from "./gate/scan-steps.mjs";
import { CARGO_PROFILE_TEMPLATE, checkManifestProfiles, loadCargoProfileTemplate } from "./cargo-profile-contract.mjs";
import { defaultReleaseConfigFile, isJsonReleaseConfig } from "./release-config.mjs";

const parseToml = loadTomlParse();
const PACKAGE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)));
export const STANDARD_VERSION = "2026-12-11.1";
export const CANONICAL_RUST_CHANNEL = "1.100.1";
export const CANONICAL_RUST_COMPONENTS = Object.freeze(["rustfmt", "clippy"]);
export const CANONICAL_TOOLCHAIN_TOML = `[toolchain]\nchannel = "${CANONICAL_RUST_CHANNEL}"\ncomponents = ["rustfmt", "clippy"]\n`;
export const CANONICAL_RELEASE_PROFILE = Object.freeze({ panic: "unwind", strip: "symbols" });
// Every Cargo command of a Tauri workspace clears the bundled files the commit does not have (S3): the package step stages them.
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
const FIXTURE_DIR_PATTERN = /(^|\/)(?:fixtures?|testdata|examples?|vendor|archive|out|node_modules|target|\.work|\.factory-work|\.sandbox|dogfood|fixture-app|sample-app|probes|spikes|ci\/consumers|gate-acceptance\/live-fixture)\//;

// What gate-standard reads (inputs.go), as the same patterns.
const RE_INCLUDED = /\binclude_(?:str|bytes)!\s*\(\s*"([^"]+)"/g;
const RE_RERUN = /cargo::?rerun-if-changed=([^"{}\s)]+|\{[A-Za-z_][A-Za-z0-9_]*\})/g;
const RE_STR_CONST = /\bconst\s+([A-Za-z_][A-Za-z0-9_]*)\s*:\s*&(?:'static\s+)?str\s*=\s*"([^"]+)"/g;
const RE_PATH_VALUE = /\bpath\s*=\s*["']([^"']+)["']/g;


const toPosix = (p) => String(p).replace(/\\/g, "/").replace(/^\.\//, "").replace(/\/+$/, "") || ".";
const clean = (p) => path.posix.normalize(String(p).replace(/\\/g, "/")).replace(/\/+$/, "") || ".";
const pjoin = (...parts) => clean(path.posix.join(...parts));
const under = (p, r) => { const root = clean(r); return root === "." || p === root || p.startsWith(`${root}/`); };
const coveredBy = (p, reads) => reads.some((r) => under(p, r));
const globRe = (pattern) => new RegExp(`^${pattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, "[^/]*").replace(/\?/g, "[^/]")}$`);
const isTable = (v) => v && typeof v === "object" && !Array.isArray(v);
const stepCmd = (step) => (typeof step === "string" ? step : String(step?.cmd ?? ""));
const readText = (file) => { try { return fs.readFileSync(file, "utf8"); } catch { return null; } };
const readJson = (file) => { try { return JSON.parse(fs.readFileSync(file, "utf8").replace(/^\uFEFF/, "")); } catch { return null; } };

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

// Classify a compile-time env var name per P0-4 security classification.
export function classifyBuildEnv(name) {
  if (MACHINE_ENV.has(name) || VITE_BUILTIN_ENV.has(name) || CARGO_BUILTIN_PREFIXES.some((p) => name.startsWith(p))) return "builtin";
  if (SECRET_ENV_PATTERN.test(name)) return "secret";
  return "build-input";
}

// App-owned overrides live in `right-release.standard.json` (strict JSON, never executed); a JSON release
// config's `standard` block is read when the sidecar is absent.
export const STANDARD_SIDECAR = "right-release.standard.json";
// RustRight STANDARD.md W1: the gate's stand-in is the only compiler wrapper. The four names its own checker reads
// (qualification-gate/src/standard/main.go, `wrapper`), matched as it matches them: on the file's whole text, so a comment
// that names one is refused as well.
export const COMPILER_WRAPPER_NAMES = /sccache|RUSTC_WRAPPER|rustc-wrapper|RUSTC_WORKSPACE_WRAPPER/i;
const STANDARD_TOOLCHAIN_PROFILES = Object.freeze(["minimal", "default", "complete"]);
const STANDARD_SYSTEMS = Object.freeze(["windows", "macos", "linux"]);
const RUST_TARGET = /^[a-z0-9][a-z0-9_.]*(?:-[a-z0-9_.]+)+$/;
const CARGO_FEATURE = /^[A-Za-z0-9_][A-Za-z0-9_+.-]*(?:\/[A-Za-z0-9_][A-Za-z0-9_+.-]*)?$/;
export function readAppManifestFacts(repo) {
  const configFile = defaultReleaseConfigFile(repo);
  const hasCfg = fs.existsSync(path.join(repo, configFile));
  const side = readJson(path.join(repo, STANDARD_SIDECAR));
  const legacy = hasCfg && isJsonReleaseConfig(configFile) ? (readJson(path.join(repo, configFile)) ?? {}).standard : null;
  const std = side ?? legacy ?? {};
  const obj = (v) => (v && typeof v === "object" && !Array.isArray(v) ? v : {});
  const arr = (v) => (Array.isArray(v) ? v : []);
  // These values are written into other files (rust-toolchain.toml, gate.json command lines). One that is not
  // what its place takes is left out and reported; sync never writes it.
  const problems = [];
  const source = side ? STANDARD_SIDECAR : configFile;
  const table = (v, name) => {
    if (v === undefined || v === null) return {};
    if (typeof v === "object" && !Array.isArray(v)) return v;
    problems.push(`${name} must be a table`);
    return {};
  };
  const list = (v, name, ok, what) => {
    if (v === undefined || v === null) return [];
    if (!Array.isArray(v)) { problems.push(`${name} must be a list`); return []; }
    const kept = [];
    for (const item of v) { if (ok(item)) kept.push(item); else problems.push(`${name} has ${JSON.stringify(item)}, which is not ${what}`); }
    return kept;
  };
  const oneLine = (s) => typeof s === "string" && s.trim() !== "" && !/[\r\n\0]/.test(s);
  const isSystem = (s) => STANDARD_SYSTEMS.includes(s);
  const tc = table(std.toolchain, "toolchain");
  let profile = null;
  if (tc.profile !== undefined && tc.profile !== null) {
    if (STANDARD_TOOLCHAIN_PROFILES.includes(tc.profile)) profile = tc.profile;
    else problems.push(`toolchain.profile is ${JSON.stringify(tc.profile)}; rustup has ${STANDARD_TOOLCHAIN_PROFILES.join(", ")}`);
  }
  const workspaceOverrides = {};
  for (const [id, raw] of Object.entries(table(std.workspaces, "workspaces"))) {
    const at = `workspaces.${id}`;
    const ov = table(raw, at);
    for (const key of Object.keys(ov)) if (!["features", "extraB", "systems", "onePass"].includes(key)) problems.push(`${at}.${key} is not a key sync reads (features, extraB, systems, onePass)`);
    let onePass = false;
    if (ov.onePass !== undefined && ov.onePass !== null) {
      if (typeof ov.onePass === "boolean") onePass = ov.onePass;
      else problems.push(`${at}.onePass must be true or false`);
    }
    workspaceOverrides[id] = {
      onePass,
      features: list(ov.features, `${at}.features`, (f) => typeof f === "string" && CARGO_FEATURE.test(f), "a Cargo feature name"),
      systems: list(ov.systems, `${at}.systems`, isSystem, `one of ${STANDARD_SYSTEMS.join(", ")}`),
      // A row is a command line, or { cmd, systems } as sync's own rows are.
      extraB: list(ov.extraB, `${at}.extraB`, (step) => oneLine(step) || (step && typeof step === "object" && !Array.isArray(step) && oneLine(step.cmd)
        && Object.keys(step).every((k) => k === "cmd" || k === "systems") && (step.systems === undefined || (Array.isArray(step.systems) && step.systems.length > 0 && step.systems.every(isSystem)))),
        "a one-line command or { cmd, systems }"),
    };
  }
  return {
    configFile: hasCfg ? configFile : null,
    sidecar: side ? STANDARD_SIDECAR : null,
    capabilities: arr(std.capabilities),
    excludeWorkspaces: arr(std.excludeWorkspaces),
    envAllow: arr(std.env),
    extraReads: obj(std.extraReads),
    ciWorkflow: typeof std.ciWorkflow === "string" ? std.ciWorkflow : null,
    toolchain: { profile, targets: list(tc.targets, "toolchain.targets", (t) => typeof t === "string" && RUST_TARGET.test(t), "a Rust target name") },
    fingerprints: list(std.fingerprints, "fingerprints", oneLine, "a one-line command"),
    // { [workspaceId]: { features: string[], extraB: (string|step)[], systems: string[], onePass: boolean } }, validated above.
    workspaceOverrides,
    standardProblems: problems.map((message) => ({ rule: "standard-overrides", file: source, message })),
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

// The crate a file is part of: the nearest folder above it with a manifest ("-" for none), as inputs.go owner().
function ownerOf(file, fileSet) {
  for (let d = path.posix.dirname(file); ; d = path.posix.dirname(d)) {
    if (fileSet.has(pjoin(d, "Cargo.toml"))) return d;
    if (d === "." || d === "/") return "-";
  }
}

// The crates a workspace compiles and the folders and files that make them read (S1): its Cargo root, that root's
// members, every crate those reach by `path`. A crate is read whole; a virtual root and a root package are read by
// manifest and sources. Read from the committed manifests and never by running Cargo, so it is the same on every host.
function crateClosure(info, ws) {
  const files = info.fileSet;
  const dir = clean(`/${ws.dir}`).replace(/^\/+|\/+$/g, "") || ".";
  const crates = [];
  const members = new Set();
  const memberPatterns = new Map();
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
  if (files.has(pjoin(dir, "Cargo.toml"))) visit(dir, true);
  else {
    // A Tauri frontend folder whose Cargo root is the `[workspace]` manifest one folder below it.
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
    try {
      const parsed = parseToml(manifest);
      const patterns = parsed.workspace?.members ?? [];
      memberPatterns.set(crate, patterns);
      for (const pattern of patterns) {
        const re = globRe(pjoin(crate, pattern, "Cargo.toml"));
        for (const f of [...files].sort()) if (re.test(f)) visit(path.posix.dirname(f), true);
      }
      // An external path crate can inherit both package fields and path dependencies
      // from a different Cargo workspace. Resolve those paths at their defining root.
      if (crate !== dir && /\bworkspace\s*=\s*(?:true|["'])/.test(manifest)) {
        const explicit = parsed.package?.workspace;
        for (let d = explicit ? pjoin(crate, explicit) : path.posix.dirname(crate); !d.startsWith("../") && d !== ".." && d !== "/"; d = path.posix.dirname(d)) {
          const parent = pjoin(d, "Cargo.toml");
          const workspace = files.has(parent) && parseToml(text(d)).workspace;
          if (workspace) {
            if (!seen.has(d)) needs.add(parent);
            for (const table of [parsed, ...Object.values(parsed.target ?? {})]) {
              for (const kind of ["dependencies", "dev-dependencies", "build-dependencies"]) {
                for (const [name, spec] of Object.entries(table[kind] ?? {})) {
                  const dep = workspace.dependencies?.[name];
                  if (spec?.workspace && dep?.path) visit(pjoin(d, dep.path));
                }
              }
            }
            break;
          }
          if (d === "." || explicit) break;
        }
      }
    } catch (error) {
      warnings.push(`workspace ${ws.id}: cannot determine members of ${crate}/Cargo.toml (${error.message})`);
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
  return { crates, members, memberPatterns, needs: [...needs], warnings };
}

// Libraries and doctests of the workspace's own packages, from the manifests (never from running Cargo).
function packageFacts(info, closure) {
  let hasLib = false;
  let hasDocLib = false;
  let hasExtraTargets = false;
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
    // Example and bench targets: only `clippy --all-targets` and `test --no-run --all-targets` compile them.
    if (["examples", "benches"].some((d) => info.treePaths.has(pjoin(crate, d))) || Array.isArray(parsed.example) || Array.isArray(parsed.bench)) hasExtraTargets = true;
    const lib = isTable(parsed.lib) ? parsed.lib : {};
    if (!info.fileSet.has(pjoin(crate, typeof lib.path === "string" ? lib.path : "src/lib.rs"))) continue;
    hasLib = true;
    const types = Array.isArray(lib["crate-type"]) ? lib["crate-type"] : ["lib"];
    if (lib.doctest !== false && (lib["proc-macro"] === true || types.some((t) => t === "lib" || t === "rlib"))) hasDocLib = true;
  }
  return { hasLib, hasDocLib, hasExtraTargets };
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
  const manifestFacts = readAppManifestFacts(absRepo);
  const defaultBranch = git(absRepo, ["rev-parse", "--abbrev-ref", "HEAD"]) || "main";
  const capabilities = new Set(manifestFacts.capabilities);

  // Discover Cargo workspace roots (non-fixture Cargo.lock + [workspace] roots).
  const cargoLocks = files.filter((f) => f.endsWith("Cargo.lock") && !isFixture(f));
  const workspaceRoots = [];
  for (const lock of cargoLocks) {
    const dir = toPosix(path.dirname(lock));
    const manifestRel = dir === "." ? "Cargo.toml" : `${dir}/Cargo.toml`;
    if (!fileSet.has(manifestRel)) continue;
    const raw = readText(path.join(absRepo, manifestRel)) ?? "";
    const isWs = /^\[workspace\]/m.test(raw);
    const hasTauri = /\btauri-build\b/.test(raw) || files.some((f) => f.startsWith(dir === "." ? "src-tauri/tauri." : `${dir}/tauri.`));
    const isWindowsOnly = /(^|\/)(windows|winadmin)$/.test(dir);
    // QA harnesses: compiled here (lint and test --no-run), run against the installed app elsewhere.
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
  const committed = (p) => treePaths.has(clean(p));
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

  // Toolchains
  const toolchains = files
    .filter((f) => (path.basename(f) === "rust-toolchain.toml" || path.basename(f) === "rust-toolchain") && !isFixture(f))
    .map((f) => {
      const raw = readText(path.join(absRepo, f)) ?? "";
      let parsed = {};
      try { parsed = parseToml(raw); } catch { /* ignore */ }
      const tc = parsed.toolchain ?? {};
      return {
        file: f,
        channel: tc.channel ?? null,
        components: Array.isArray(tc.components) ? tc.components : [],
        targets: Array.isArray(tc.targets) ? tc.targets : [],
      };
    });

  // Cargo profile contract checks (K7 + P1/P5) across all non-fixture Cargo.tomls
  const template = loadCargoProfileTemplate(CARGO_PROFILE_TEMPLATE);
  const profileFindings = [];
  for (const f of files.filter((p) => p.endsWith("Cargo.toml") && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    let parsed;
    try { parsed = parseToml(raw); } catch { continue; }
    const isRoot = Boolean(parsed.workspace) || cargoLocks.includes(toPosix(path.posix.join(path.dirname(f), "Cargo.lock")));
    if (!isRoot && !parsed.profile) continue;
    const issues = checkManifestProfiles(parsed, template, f);
    for (const iss of issues) profileFindings.push(iss);
  }

  // .cargo/config.toml checks (P0-2)
  const cargoConfigFindings = [];
  for (const f of files.filter((p) => (p.endsWith(".cargo/config.toml") || p.endsWith(".cargo/config")) && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    if (/rustflags\s*=/m.test(raw)) cargoConfigFindings.push({ file: f, rule: "cargo-rustflags", message: "sets rustflags in .cargo/config.toml (breaks cross-app crate seeding; move link args to build.rs)" });
    if (COMPILER_WRAPPER_NAMES.test(raw)) cargoConfigFindings.push({ file: f, rule: "W1", message: "sets rustc-wrapper or sccache (gate owns compiler wrapper)" });
    if (/target-dir\s*=/m.test(raw)) cargoConfigFindings.push({ file: f, rule: "cargo-target-dir", message: "overrides target-dir (gate owns CARGO_TARGET_DIR)" });
  }

  // Rust sources: what each crate includes and what its build script watches (S1, M2), grouped by the crate that owns the file.
  const crateFacts = new Map(); // crate -> { includes: [repo path], watches: [{ buildRs, target }] }
  for (const f of files.filter((p) => p.endsWith(".rs"))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    const crate = ownerOf(f, fileSet);
    if (!crateFacts.has(crate)) crateFacts.set(crate, { includes: [], watches: [] });
    const facts = crateFacts.get(crate);
    for (const m of raw.matchAll(RE_INCLUDED)) facts.includes.push(pjoin(path.posix.dirname(f), m[1]));
    if (path.posix.basename(f) !== "build.rs") continue;
    const consts = new Map();
    for (const m of raw.matchAll(RE_STR_CONST)) consts.set(m[1], m[2]);
    for (const m of raw.matchAll(RE_RERUN)) {
      const watched = m[1].startsWith("{") ? consts.get(m[1].slice(1, -1)) : m[1]; // a constant of the script's
      if (!watched) continue;
      const target = pjoin(path.posix.dirname(f), watched);
      if (target === ".git" || target.startsWith(".git/")) continue; // B1's
      facts.watches.push({ buildRs: f, target });
    }
  }

  // build.rs hazards (B1, B2, missing rerun-if-changed) & compile-time env vars (P0-4)
  const buildRsFindings = [];
  // A build script that runs git is a finding unless ci/build-script-scope.json holds a reviewed exception for it at the
  // script's own sha256 (the record gate-standard reads: one `git` kind, a reason, no other kinds).
  const ledger = readJson(path.join(absRepo, "ci/build-script-scope.json"));
  const reviewedGit = (file, raw) => {
    const digest = crypto.createHash("sha256").update(raw).digest("hex");
    const rows = (Array.isArray(ledger?.exceptions) ? ledger.exceptions : []).filter((e) => e?.file === file);
    return rows.length === 1 && rows[0].sha256 === digest && Array.isArray(rows[0].kinds) && rows[0].kinds.length === 1 && rows[0].kinds[0] === "git" && typeof rows[0].reason === "string" && rows[0].reason.trim() !== "";
  };
  const envVarsFound = new Map();
  const recordEnv = (name, file) => {
    const kind = classifyBuildEnv(name);
    if (kind === "builtin") return;
    if (!envVarsFound.has(name)) envVarsFound.set(name, { name, classification: kind, files: [] });
    const entry = envVarsFound.get(name);
    if (!entry.files.includes(file) && entry.files.length < 5) entry.files.push(file);
  };

  for (const f of files.filter((p) => path.posix.basename(p) === "build.rs" && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    const dir = path.dirname(f);
    if (/Command::new\s*\(\s*"git"|rev-parse|--git-dir|rerun-if-changed=[^"\n]*\.git\b/.test(raw) && !reviewedGit(f, raw)) {
      buildRsFindings.push({ file: f, rule: "B1", message: "build.rs queries git or watches .git/HEAD (forces recompile on every commit)" });
    }
    if (/provision_runtime|reqwest::|ureq::|http_get|curl|Invoke-WebRequest/.test(raw)) {
      buildRsFindings.push({ file: f, rule: "B2-network", message: "build.rs performs network provisioning or writes outside OUT_DIR" });
    }
    for (const m of raw.matchAll(/cargo:rerun-if-changed=([^"}\n]+)/g)) {
      const target = m[1].trim();
      if (!target || target.includes("{") || target.startsWith("$")) continue;
      const rel = toPosix(path.posix.normalize(path.posix.join(dir, target)));
      if (!rel.startsWith("..") && !files.some((p) => p === rel || p.startsWith(`${rel}/`))) {
        buildRsFindings.push({ file: f, rule: "B2-missing-watch", message: `build.rs unconditionally watches nonexistent path ${target} (causes permanent rebuilds)` });
      }
    }
    for (const m of raw.matchAll(/(?:std::env::var(?:_os)?|env::var(?:_os)?)\s*\(\s*"([A-Z0-9_]+)"/g)) recordEnv(m[1], f);
  }

  for (const f of files.filter((p) => p.endsWith(".rs") && path.posix.basename(p) !== "build.rs" && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    for (const m of raw.matchAll(/\b(?:option_)?env!\s*\(\s*"([A-Z0-9_]+)"/g)) recordEnv(m[1], f);
  }
  for (const f of files.filter((p) => /\.(?:ts|tsx|js|mjs)$/.test(p) && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    for (const m of raw.matchAll(/import\.meta\.env\.([A-Z0-9_]+)/g)) recordEnv(m[1], f);
  }

  // Staging scripts hardcoding target/release
  const stagingFindings = [];
  for (const f of files.filter((p) => /(^|\/)scripts\/.*\.(?:mjs|js|sh|ps1)$/.test(p) && !/\.test\.[cm]?js$/.test(p) && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    if (/join\([^)]*"target"\s*,\s*"release"|target[\\/]release/.test(raw) && !/CARGO_TARGET_DIR|GATE_TARGET_DIR/.test(raw)) {
      stagingFindings.push({ file: f, rule: "G7-target-dir", message: "hardcodes target/release instead of reading CARGO_TARGET_DIR (crashes under Go gate)" });
    }
  }

  // Retired package entry points and the old preflight spelling. Leave the informational check --list alone.
  const doorFindings = [];
  for (const f of files.filter((p) => path.basename(p) === "package.json" && !isFixture(p))) {
    const pkg = readJson(path.join(absRepo, f));
    for (const [k, v] of Object.entries(pkg?.scripts ?? {})) {
      if (typeof v !== "string") continue;
      if (/\brightkit-host-gate\b|\brustright\s+cargo\b|\brightkit-gate\s+(?:--to(?:=|\s+))?check(?=\s|$)(?!\s+--list\b)/.test(v)) {
        doorFindings.push({ file: f, script: k, cmd: v, rule: "I1-dead-door" });
      }
    }
  }

  // Workflows (C1/W1)
  const workflowFindings = [];
  const workflows = files.filter((p) => p.startsWith(".github/workflows/") && /\.(?:yml|yaml)$/.test(p));
  for (const wf of workflows) {
    const raw = readText(path.join(absRepo, wf)) ?? "";
    if (/^\s*(?:push|pull_request(?:_target)?)\s*:/m.test(raw)) {
      workflowFindings.push({ file: wf, rule: "C1-trigger", message: "triggers on push or pull_request (must be workflow_dispatch only)" });
    }
    if (COMPILER_WRAPPER_NAMES.test(raw)) {
      workflowFindings.push({ file: wf, rule: "W1-sccache", message: "names sccache or a compiler wrapper (RUSTC_WRAPPER, rustc-wrapper, RUSTC_WORKSPACE_WRAPPER), in a step or in a comment (gate owns compiler wrapper)" });
    }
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
    profileFindings,
    cargoConfigFindings,
    buildRsFindings,
    envVars: [...envVarsFound.values()].sort((a, b) => a.name.localeCompare(b.name)),
    stagingFindings,
    doorFindings,
    workflows,
    workflowFindings,
  };
}

// Render canonical [profile.release] text cleanly inside an existing Cargo.toml without clobbering comments or other tables.
export function normalizeCargoProfilesText(raw) {
  const lines = raw.split(/\r?\n/);
  const out = [];
  let skipTable = false;
  let inRelease = false;
  let sawRelease = false;
  const emitCanonicalRelease = () => {
    out.push("[profile.release]");
    out.push('panic = "unwind"');
    out.push('strip = "symbols"');
  };

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const trimmed = line.trim();
    const header = /^\[profile\.([^\]]+)\]\s*$/.exec(trimmed);
    const anyHeader = /^\[/.test(trimmed);
    if (header) {
      const name = header[1];
      if (name === "release") {
        sawRelease = true;
        inRelease = true;
        skipTable = false;
        emitCanonicalRelease();
      } else {
        inRelease = false;
        skipTable = true;
      }
      continue;
    }
    if (anyHeader) {
      inRelease = false;
      skipTable = false;
      out.push(line);
      continue;
    }
    if (inRelease && (trimmed === "" || trimmed.startsWith("#"))) { out.push(line); continue; }
    if (skipTable || inRelease) continue;
    out.push(line);
  }
  if (!sawRelease) {
    if (out.length && out[out.length - 1].trim() !== "") out.push("");
    emitCanonicalRelease();
  }
  return `${out.join("\n").replace(/\n{3,}/g, "\n\n").trimEnd()}\n`;
}

// Frontend files a Tauri setup step reads (relative to the frontend folder), and the ones `pnpm install` reads.
const FRONTEND_FILE = /^(?:package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|\.npmrc|tsconfig(?:\.[\w-]+)?\.json|vite\.config\.[cm]?[jt]s|[^/]+\.html)$/;
const INSTALL_FILE = /^(?:package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|\.npmrc)$/;

// Type checking is analysis, so it belongs before either local compilation or
// hosted dispatch. Its check copy gets its own frozen, script-free dependency
// install; the later asset build keeps a separate node_modules directory.
function typecheckFrontend(step, dir = ".") {
  let command = stepCmd(step);
  for (const prefix of [`set TAURI_CONFIG=${TAURI_CLEAR_CONFIG}&& `, `TAURI_CONFIG='${TAURI_CLEAR_CONFIG}' `]) if (command.startsWith(prefix)) command = command.slice(prefix.length);
  const match = /^pnpm(?: --dir ([A-Za-z0-9_./-]+))? exec (?:tsc --noEmit|right-release typecheck(?: --read=[A-Za-z0-9_./-]+)+)$/.exec(command);
  return match ? pjoin(dir, match[1] ?? ".") : null;
}

function frontendTypecheck(info, frontend, problems, existingChecks = []) {
  const refuse = (message) => { problems.push({ rule: "GATE-typescript-preflight", file: pjoin(frontend, "tsconfig.json"), message }); return null; };
  if (!/^[A-Za-z0-9_./-]+$/.test(frontend) || frontend === ".." || frontend.startsWith("../")) return refuse(`frontend ${frontend} cannot be represented safely in a generated command; declare its preflight explicitly`);
  const lockRoots = info.files.filter((f) => path.posix.basename(f) === "pnpm-lock.yaml" && !isFixture(f)).map((f) => path.posix.dirname(f));
  const lockOf = (dir) => lockRoots.filter((root) => root === "." || dir === root || dir.startsWith(`${root}/`)).sort((a, b) => b.length - a.length)[0];
  const lockRoot = lockOf(frontend);
  if (lockRoot === undefined) return refuse(`frontend ${frontend} needs a committed pnpm-lock.yaml before its frozen preflight install can be generated`);
  const manifests = new Map(info.files.filter((f) => path.posix.basename(f) === "package.json" && !isFixture(f)).map((f) => [path.posix.dirname(f), readJson(path.join(info.repo, f))]));
  const local = new Map();
  for (const [dir, pkg] of manifests) if (typeof pkg?.name === "string" && lockOf(dir) === lockRoot) {
    if (!local.has(pkg.name)) local.set(pkg.name, []);
    local.get(pkg.name).push(dir);
  }
  const reached = new Set(), todo = [frontend];
  while (todo.length) {
    const dir = todo.pop();
    if (reached.has(dir)) continue;
    reached.add(dir);
    const pkg = manifests.get(dir);
    if (!isTable(pkg)) return refuse(`frontend dependency ${dir} has no readable committed package.json`);
    for (const [name, spec] of Object.entries({ ...pkg.dependencies, ...pkg.devDependencies, ...pkg.optionalDependencies, ...pkg.peerDependencies })) {
      if (typeof spec !== "string") return refuse(`dependency ${name} in ${dir}/package.json has no string version`);
      if (/^(?:file|link):/.test(spec)) {
        const location = spec.slice(spec.indexOf(":") + 1);
        if (path.posix.isAbsolute(location) || /^[A-Za-z]:|\\/.test(location)) return refuse(`local dependency ${name} at ${spec} leaves the committed input model; declare its preflight explicitly`);
        const target = pjoin(dir, location);
        if (target === ".." || target.startsWith("../") || path.posix.isAbsolute(target) || !manifests.has(target)) return refuse(`local dependency ${name} at ${spec} needs an explicit committed source/type declaration for compile-free preflight`);
        todo.push(target);
      } else {
        const candidates = local.get(name) ?? [];
        if (candidates.length > 1 || spec.startsWith("workspace:") && candidates.length !== 1) return refuse(`workspace dependency ${name} of ${dir} is ambiguous or missing; declare its preflight input closure`);
        if (candidates.length === 1) todo.push(candidates[0]);
      }
    }
  }
  const reach = tsconfigReach(info.repo, frontend, { read: info.readRepo, exists: (f) => info.fileSet.has(f) });
  if (!reach.ok) return refuse(`cannot resolve compile-free TypeScript inputs: ${reach.why}`);
  for (const config of reach.configs) {
    const doc = parseJsonc(info.readRepo(config));
    if (Array.isArray(doc.references) && doc.references.length) return refuse(`${config} declares project references that may need generated declarations; provide a compile-free typecheck configuration instead of silently building them before preflight`);
  }
  const exportedTypes = (value, named = false) => typeof value === "string" ? named ? [value] : [] : Array.isArray(value) ? value.flatMap((row) => exportedTypes(row, named)) : isTable(value) ? Object.entries(value).flatMap(([key, row]) => exportedTypes(row, named || key === "types")) : [];
  for (const dir of reached) {
    if (dir === frontend) continue;
    const pkg = manifests.get(dir);
    for (const declared of [pkg.types, pkg.typings, ...exportedTypes(pkg.exports)].filter((value) => typeof value === "string")) {
      const file = pjoin(dir, declared), fixed = file.split(/[?*]/)[0];
      const committed = /[?*]/.test(file) ? info.files.some((f) => f.startsWith(fixed)) : info.fileSet.has(file);
      if (!committed) return refuse(`TypeScript dependency ${dir} requires uncommitted declarations ${declared}; commit the type inputs or declare a compile-free producer before generating preflight`);
    }
  }
  const installReads = info.files.filter((f) => INSTALL_FILE.test(path.posix.basename(f)) && lockOf(path.posix.dirname(f)) === lockRoot);
  for (const dir of reached) installReads.push(pjoin(dir, "package.json"));
  for (let dir = lockRoot; ; dir = path.posix.dirname(dir)) {
    if (info.fileSet.has(pjoin(dir, ".npmrc"))) installReads.push(pjoin(dir, ".npmrc"));
    if (dir === ".") break;
  }
  // Patched dependencies are install inputs too, without widening this to the
  // frontend's source files or running pnpm hooks.
  installReads.push(...info.files.filter((f) => f.endsWith(".patch") && lockOf(path.posix.dirname(f)) === lockRoot));
  const dirFlag = frontend === "." ? "" : ` --dir ${frontend}`;
  const declared = existingChecks.filter((check) => isTable(check) && typecheckFrontend(check, check.dir ?? ".") === frontend);
  if (declared.length > 1) return refuse(`frontend ${frontend} has multiple identical typechecks; reconcile their application-owned declarations before regeneration`);
  // The check names the frontend, the local packages it reaches and its install's files, never the whole repository
  // (the standard's S1). Plain tsc may follow a relative import anywhere, so the command is right-release's, which
  // fails when tsc opens a repository file outside those names (gate/scan-steps.mjs typecheckCommand).
  // A frontend at the repository's root cannot be named by its folder, which is the whole repository. What its tsconfig lists
  // names it instead: the folders and files of `include` and `files`, the configs themselves, and (below) its install. A
  // tsconfig that lists nothing type checks everything under its folder, and one that lists "." says so.
  let named = [];
  if (frontend === ".") {
    const lists = (config) => { const doc = parseJsonc(info.readRepo(config)); return [doc.include, doc.files].some((v) => Array.isArray(v) && v.some((x) => typeof x === "string")); };
    if (!reach.configs.some(lists)) return refuse("the frontend is the repository's root and its tsconfig lists no \"include\" or \"files\", so its type check would read the whole repository; list the folders it checks");
    if (reach.paths.includes(".")) return refuse("the frontend is the repository's root and its tsconfig lists \".\", so its type check would read the whole repository; list the folders it checks");
    named = [...reach.configs, ...reach.paths].filter((f) => !f.split("/").includes("node_modules"));
  }
  const folders = [...new Set([...[...reached].filter((d) => d !== "." || frontend !== "."), ...named])].sort();
  const outside = [...reach.configs, ...reach.paths].filter((f) => !f.split("/").includes("node_modules") && !folders.some((d) => f === d || f.startsWith(`${d}/`)));
  if (outside.length) return refuse(`the tsconfig of ${frontend} reaches ${outside.join(", ")}, outside the frontend and the packages it declares`);
  const reads = [...new Set([...folders, ...installReads.filter((f) => !folders.some((d) => f.startsWith(`${d}/`)))])].sort();
  const odd = reads.find((r) => !TYPECHECK_PATH.test(r));
  if (odd !== undefined) return refuse(`${odd} cannot be named in a generated command; rename it or declare the preflight explicitly`);
  return {
    check: { id: declared[0]?.id ?? `typecheck-${frontend === "." ? "root" : frontend.replace(/[^A-Za-z0-9_-]+/g, "-")}`, kind: "node", dir: declared[0]?.dir ?? ".", cmd: `pnpm${dirFlag} exec right-release typecheck ${reads.map((r) => `--read=${r}`).join(" ")}`, reads },
    setup: { cmd: `pnpm${dirFlag} install --frozen-lockfile --ignore-scripts --ignore-pnpmfile`, reads: [...new Set(installReads)].sort(), outputs: [pjoin(frontend, "node_modules")] },
  };
}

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

// Whether an existing rust-toolchain.toml already says what sync would write: the same channel, profile, targets and
// components, whatever the order of the components (an app pinned [clippy, rustfmt] is not churned).
function sameToolchain(current, want) {
  if (current === null) return false;
  if (current === want) return true;
  try {
    const norm = (text) => JSON.stringify(Object.entries(parseToml(text).toolchain ?? {}).map(([k, v]) => [k, Array.isArray(v) ? [...v].sort() : v]).sort(([x], [y]) => x.localeCompare(y)));
    return norm(current) === norm(want);
  } catch { return false; }
}

// The feature a Tauri desktop binary is built with where it ships (the apps' `tauri build` turns it on).
export const TAURI_SHIPPED_FEATURE = "tauri/custom-protocol";

// Whether a package this workspace selects (`--workspace`: its Cargo root and members) depends on `tauri`.
function dependsOnTauri(info, closure) {
  const isTauri = (name, spec) => name === "tauri" || (isTable(spec) && spec.package === "tauri");
  const tables = (parsed) => [parsed.dependencies, ...Object.values(isTable(parsed.target) ? parsed.target : {}).map((t) => (isTable(t) ? t.dependencies : null))];
  for (const crate of closure.crates) {
    if (!closure.members.has(crate)) continue;
    let parsed;
    try { parsed = parseToml(info.readRepo(pjoin(crate, "Cargo.toml")) ?? ""); } catch { continue; }
    if (!parsed.package) continue;
    if (tables(parsed).some((t) => isTable(t) && Object.entries(t).some(([name, spec]) => isTauri(name, spec)))) return true;
  }
  return false;
}

// Render canonical `gate.json` for a discovered repository.
// RK-04: the standard check is mandatory on every app sync writes a gate.json for. `includeStandardFloor` is kept so the old
// `--include-standard-floor` flag still parses; it changes nothing, because the marker is always written.
// RustRight reads it as exactly {"id": "standard", "standard": true} (qualification-gate/src/config.go:358-373) and takes the
// command and the SHA-256 pins of the standard program from the machine's floor.json (config.go:782-824), never from this file.
export const STANDARD_CHECK = Object.freeze({ id: "standard", standard: true });

// Generated defaults are not authority to erase an application's own work.
// Keep additional declarations verbatim. Only a recognized old generated form
// is upgraded automatically; two competing native plans require an explicit
// declaration instead of silently dropping one or compiling both.
const gatePhaseNames = ["setup", "b", "build", "tests", "package"];
const sameData = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const uniqueData = (items) => items.filter((item, i) => items.findIndex((other) => sameData(item, other)) === i);
const managedCommand = (step) => stepCmd(step).replace(/ --features tauri\/custom-protocol(?:,([^\s]+))?/, (_, rest) => rest ? ` --features ${rest}` : "");
const stepSystems = (step) => typeof step === "string" ? [] : [...(step.systems ?? [])].sort();
const managedMatch = (a, b) => managedCommand(a) === managedCommand(b) && sameData(stepSystems(a), stepSystems(b));
// A read of the whole repository is what the standard's S1 refuses, so it is never an app declaration to keep: the generated names replace it.
const unwidened = (reads) => (reads ?? []).filter((r) => r !== "." && r !== "./");
const hasNativeCommand = (step) => /(?:^|[\s;&|])(?:cargo|rustc|rustdoc|clippy-driver|swiftc?|clang(?:\+\+)?|gcc|g\+\+|cl)(?:\.exe)?\s/.test(stepCmd(step));

export function preserveAppGate(existing, generated, { excluded = [], problems = [] } = {}) {
  if (!existing) return generated;
  const refuse = (message) => problems.push({ rule: "GATE-preserve-declaration", file: "gate.json", message });
  if (!isTable(existing)) { refuse("gate.json must be an object; its existing contents will not be replaced"); return generated; }
  for (const key of ["checks", "workspaces", "setup", "fingerprints", "env"]) {
    if (existing[key] !== undefined && !Array.isArray(existing[key])) { refuse(`${key} must be an array; its existing contents will not be replaced`); return existing; }
  }
  // Validate the lists this merge needs before reading or combining them. A
  // malformed app declaration is a repair request, never a thrown exception or
  // permission to replace that declaration with defaults.
  const stringLists = (row, keys, where) => {
    for (const key of keys) if (row[key] !== undefined && (!Array.isArray(row[key]) || row[key].some((item) => typeof item !== "string"))) {
      refuse(`${where}${key} must be an array of strings; its existing contents will not be replaced`);
      return false;
    }
    return true;
  };
  if (!stringLists(existing, ["env", "fingerprints"], "")) return existing;
  for (const check of existing.checks ?? []) if (isTable(check) && !stringLists(check, ["reads", "systems"], `check ${check.id}.`)) return existing;
  for (const workspace of [{ id: "(root)", setup: existing.setup }, ...(existing.workspaces ?? [])]) {
    if (!isTable(workspace)) continue;
    if (!stringLists(workspace, ["reads", "systems"], `workspace ${workspace.id}.`)) return existing;
    for (const phase of gatePhaseNames) {
      if (workspace[phase] === undefined) continue;
      if (!Array.isArray(workspace[phase])) { refuse(`workspace ${workspace.id}.${phase} must be an array; it will not be discarded`); return existing; }
      for (const step of workspace[phase]) if (isTable(step) && !stringLists(step, ["reads", "outputs", "systems"], `workspace ${workspace.id}.${phase}.`)) return existing;
    }
  }
  const output = { ...existing, ...generated };
  const ids = new Set();
  for (const c of existing.checks ?? []) {
    if (!isTable(c) || typeof c.id !== "string" || ids.has(c.id) && c.id !== "standard") {
      refuse("checks must have unique stable ids before regeneration");
      continue;
    }
    ids.add(c.id);
  }
  output.checks = [...generated.checks];
  const generatedChecks = new Map(output.checks.map((c) => [c.id, c]));
  for (const c of existing.checks ?? []) {
    if (!isTable(c) || c.id === "standard" || c.standard === true) continue;
    const current = generatedChecks.get(c.id);
    if (!current) {
      // An old generated Cargo formatter is replaced only when the new row
      // covers the same directory. A custom fmt-* name alone proves nothing.
      const oldFormatter = /-format$/.test(c.id) && /^cargo fmt --all -- --check$/.test(c.cmd ?? "") && output.checks.some((n) => n.cmd === c.cmd && (n.dir ?? ".") === (c.dir ?? "."));
      if (!oldFormatter) output.checks.push(c);
      continue;
    }
    const oldLock = /^lock-/.test(c.id) && /^cargo metadata(?: --(?:locked|offline|no-deps|format-version 1))*$/.test(c.cmd ?? "") && current.cmd === "cargo metadata --locked --offline --format-version 1";
    if ((current.dir ?? ".") !== (c.dir ?? ".") || c.cmd !== current.cmd && !oldLock || c.kind && current.kind && c.kind !== current.kind) {
      refuse(`check ${c.id} conflicts with a generated check; preserve its command under a distinct id or declare its intended replacement before sync`);
      continue;
    }
    Object.assign(current, { ...c, ...current, reads: [...new Set([...unwidened(c.reads), ...(current.reads ?? [])])] });
  }
  const prior = new Map();
  for (const w of existing.workspaces ?? []) {
    if (!isTable(w) || typeof w.id !== "string" || prior.has(w.id)) { refuse("workspaces must have unique stable ids before regeneration"); continue; }
    prior.set(w.id, w);
  }
  output.workspaces = (generated.workspaces ?? []).map((next) => {
    const before = prior.get(next.id);
    prior.delete(next.id);
    if (!before) return next;
    if ((before.dir ?? ".") !== (next.dir ?? ".")) {
      refuse(`workspace ${next.id} changes directory from ${before.dir ?? "."} to ${next.dir ?? "."}; reconcile its app-owned commands and outputs before sync`);
      return before;
    }
    if (before.kind && before.kind !== "cargo") {
      refuse(`workspace ${next.id} declares kind ${before.kind} but is a discovered Cargo workspace; use a separate declared workspace for that workload`);
    }
    if (before.one_pass === true && next.one_pass !== true) refuse(`workspace ${next.id} declares one_pass but the generated plan does not; reconcile the standard sidecar before sync`);
    const merged = { ...before, ...next, reads: collapseReads(new Set([...unwidened(before.reads), ...(next.reads ?? [])])) };
    // Preserve explicit host and timeout requirements. A generator cannot widen
    // a platform-specific application command just because Cargo is portable.
    for (const key of ["systems", "timeout_s"]) if (before[key] !== undefined && next[key] === undefined) merged[key] = before[key];
    if (before.systems && next.systems && !sameData([...before.systems].sort(), [...next.systems].sort())) refuse(`workspace ${next.id} has conflicting platform restrictions; reconcile gate.json and ${STANDARD_SIDECAR} before sync`);
    for (const phase of gatePhaseNames) {
      const oldRows = before[phase];
      if (oldRows === undefined) continue;
      if (!Array.isArray(oldRows)) { refuse(`workspace ${next.id}.${phase} must be an array; it will not be discarded`); continue; }
      const newRows = [...(next[phase] ?? [])];
      for (const old of oldRows) {
        if (!(typeof old === "string" && old.trim() || isTable(old) && typeof old.cmd === "string" && old.cmd.trim())) { refuse(`workspace ${next.id}.${phase} contains a malformed command; it will not be discarded`); continue; }
        const frontend = phase === "b" ? typecheckFrontend(old, before.dir ?? ".") : null;
        if (frontend !== null && output.checks.some((check) => check.kind === "node" && typecheckFrontend(check, check.dir ?? ".") === frontend)) {
          if (isTable(old) && Object.keys(old).some((key) => !["cmd", "systems"].includes(key))) refuse(`workspace ${next.id}.b typecheck has custom metadata; move that declaration into its preflight check before sync`);
          // The same TypeScript analysis now runs once during preflight. Only
          // this recognized old row moves; arbitrary app commands stay intact.
          continue;
        }
        const at = newRows.findIndex((row) => managedMatch(old, row));
        if (at >= 0) {
          // Outputs, input declarations and other app-owned step metadata are
          // retained while the recognized generated command is upgraded.
          if (isTable(old)) {
            const replacement = isTable(newRows[at]) ? newRows[at] : { cmd: newRows[at] };
            const retained = { ...replacement, ...old, cmd: replacement.cmd };
            for (const key of ["reads", "outputs"]) if (old[key] !== undefined || replacement[key] !== undefined) retained[key] = [...new Set([...(replacement[key] ?? []), ...(old[key] ?? [])])];
            newRows[at] = retained;
          }
          continue;
        }
        if (newRows.some((row) => sameData(old, row))) continue;
        // Existing setup can deliberately use another frontend builder. Its
        // exact output contract replaces a default for the same outputs.
        const sameOutputs = phase === "setup" && isTable(old) && old.outputs?.length
          ? newRows.findIndex((row) => isTable(row) && sameData([...(row.outputs ?? [])].sort(), [...old.outputs].sort())) : -1;
        if (sameOutputs >= 0) { newRows[sameOutputs] = old; continue; }
        if (hasNativeCommand(old) || phase === "build" || phase === "package" && (next.package?.length ?? 0) > 0) {
          refuse(`workspace ${next.id}.${phase} contains a command that differs from the generated plan: ${stepCmd(old)}; declare the matching features/extraB or reconcile this stage before sync (neither plan is silently removed or run twice)`);
        }
        newRows.push(old);
      }
      merged[phase] = uniqueData(newRows);
    }
    return merged;
  });
  for (const w of prior.values()) {
    if (excluded.includes(w.id) || excluded.includes(w.dir ?? ".")) continue;
    // Non-Cargo/custom workspaces are real application obligations too. Their
    // declared kind and stages survive; a package-manager name is no inference.
    output.workspaces.push(w);
  }
  if (!output.workspaces.length) delete output.workspaces;
  const rootSetup = [...(generated.setup ?? [])];
  for (const old of existing.setup ?? []) {
    const match = (generated.setup ?? []).findIndex((step) => stepCmd(step) === stepCmd(old));
    if (match >= 0) {
      if (isTable(old)) {
        const next = rootSetup[match];
        rootSetup[match] = { ...next, ...old };
        for (const key of ["reads", "outputs"]) rootSetup[match][key] = [...new Set([...(next[key] ?? []), ...(old[key] ?? [])])];
      }
      continue;
    }
    const outputs = isTable(old) ? old.outputs ?? [] : [];
    if ((generated.setup ?? []).some((step) => step.outputs?.some((a) => outputs.some((b) => under(a, b) || under(b, a))))) refuse(`root setup command conflicts with the generated preflight dependency output: ${stepCmd(old)}; reconcile the setup declaration before sync`);
    rootSetup.push(old);
  }
  if (rootSetup.length) output.setup = uniqueData(rootSetup);
  for (const key of ["fingerprints"]) {
    if (existing[key] !== undefined && !Array.isArray(existing[key])) { refuse(`${key} must be an array; it will not be discarded`); continue; }
    const values = uniqueData([...(generated[key] ?? []), ...(existing[key] ?? [])]);
    if (values.length) output[key] = values;
  }
  const env = [...new Set([...(generated.env ?? []), ...(existing.env ?? [])])].sort();
  for (const name of env) if (classifyBuildEnv(name) === "secret") refuse(`existing environment input ${name} needs explicit security classification; sync will not silently remove it or grant it`);
  if (env.length) output.env = env;
  return output;
}

export function renderGateJson(info, { includeStandardFloor: _legacyFlag = false } = {}) {
  const existing = readJson(path.join(info.repo, "gate.json"));
  const excludeSet = new Set(info.manifestFacts.excludeWorkspaces);
  const activeWs = info.workspaceRoots.filter((w) => !excludeSet.has(w.dir) && !excludeSet.has(w.id));

  const checks = [];
  // The standard check is the app's floor and always the first check. Whatever an existing gate.json held under `standard`
  // (missing, altered, a second copy, extra keys) is replaced by the canonical marker, so a check run shows it as drift.
  checks.push({ ...STANDARD_CHECK });
  const onePassCandidates = [];

  const workspaces = [];
  const typechecks = new Map();
  const closureWarnings = [];
  const problems = [];
  if (fs.existsSync(path.join(info.repo, "gate.json")) && existing === null) problems.push({ rule: "GATE-preserve-declaration", file: "gate.json", message: "existing gate.json is not a readable JSON object; repair it before regeneration so its declarations cannot be lost" });
  for (const ws of activeWs) {
    const closure = crateClosure(info, ws);
    closureWarnings.push(...closure.warnings);
    const { hasLib, hasDocLib, hasExtraTargets } = packageFacts(info, closure);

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
      // A step whose output would land outside the repository is not written at all, with or without the output.
      const outside = [nm, distRelToWs].filter((p) => !inRepo(p));
      for (const p of outside) problems.push({ rule: "G2-setup-output", file: matchingTauri.file, message: `workspace ${ws.id}: the frontend setup would write ${p}, outside the repository; no setup step is written for it` });
      if (!outside.length) {
        setup.push({
          cmd: `pnpm ${pnpmDirFlag}install --frozen-lockfile`.trim(),
          reads: feReads.filter((r) => INSTALL_FILE.test(r.slice(fePrefix.length))),
          outputs: [nm],
        });
        setup.push({
          cmd: `pnpm ${pnpmDirFlag}exec vite build`.trim(),
          reads: feReads.length ? feReads : [feRootRel === "." ? "src" : feRootRel],
          outputs: [distRelToWs],
        });
      }
    }
    // What the setup steps make, from the repository's root.
    const made = setup.flatMap((s) => (s.outputs ?? []).map((o) => pjoin(ws.dir, o)));

    // M2: files `include_str!`/`include_bytes!` name, and paths a build script watches, in every crate compiled here.
    for (const crate of closure.crates) {
      const facts = info.crateFacts.get(crate);
      if (!facts) continue;
      for (const target of facts.includes) cargoReads.add(target);
      for (const w of facts.watches) if (info.treePaths.has(w.target) || coveredBy(w.target, made)) cargoReads.add(w.target);
    }
    for (const extra of Array.isArray(info.manifestFacts.extraReads[ws.id]) ? info.manifestFacts.extraReads[ws.id] : []) cargoReads.add(extra);
    if (info.manifestFacts.sidecar) cargoReads.add(info.manifestFacts.sidecar);
    checks.push({
      id: `fmt-${ws.id}`,
      kind: "cargo",
      dir: ws.dir,
      reads: collapseReads(fmtReads),
      cmd: "cargo fmt --all -- --check",
    });
    // Discovery with --no-deps never resolves Cargo.lock. Key validation on manifests, including
    // path dependencies and inherited workspace manifests, even when only a member changes.
    const lockReads = new Set([ws.lockRel, "rust-toolchain.toml"]);
    for (const crate of closure.crates) {
      const manifest = pjoin(crate, "Cargo.toml");
      lockReads.add(manifest);
      for (const pattern of closure.memberPatterns.get(crate) ?? []) {
        // A new member can match a glob without changing any known manifest.
        const prefix = pattern.split("/").findIndex((part) => /[*?[]/.test(part));
        if (prefix < 0) continue;
        const parent = pjoin(crate, ...pattern.split("/").slice(0, prefix));
        if (parent === "." || parent === ".." || parent.startsWith("../")) {
          problems.push({ rule: "R1-lock-inputs", file: manifest, message: `scope member glob ${pattern} to a tracked subdirectory` });
        } else lockReads.add(parent);
      }
    }
    for (const f of closure.needs) if (path.posix.basename(f) === "Cargo.toml") lockReads.add(f);
    for (let d = ws.dir; ; d = path.posix.dirname(d)) {
      for (const name of [".cargo/config", ".cargo/config.toml", "rust-toolchain", "rust-toolchain.toml"]) {
        const file = pjoin(d, name);
        if (info.fileSet.has(file)) lockReads.add(file);
      }
      if (d === ".") break;
    }
    checks.push({ id: `lock-${ws.id}`, kind: "cargo", dir: ws.dir, reads: collapseReads(lockReads), cmd: "cargo metadata --locked --offline --format-version 1" });
    for (const r of cargoReads) wsReads.add(r);

    // The frontend (committed, or made by setup above) and the bundled files the commit has.
    const missingBundle = [];
    for (const conf of tauriHere) {
      if (conf.frontendPath && !conf.untracked.some((u) => u.kind === "frontendDist")) wsReads.add(conf.frontendPath);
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
    // M1: every Tauri workspace clears externalBin and resources in b, build and tests, whether or not the commit has them.
    const clear = tauriHere.length > 0;

    const feRootRelForCmd = matchingTauri ? toPosix(path.posix.normalize(path.posix.join(matchingTauri.baseDir, ".."))) : ".";
    const relFeFromWs = toPosix(path.posix.relative(ws.dir === "." ? "." : ws.dir, feRootRelForCmd));
    const pnpmPrefix = relFeFromWs === "." ? "pnpm exec" : `pnpm --dir ${relFeFromWs} exec`;
    // `pnpm --dir <frontend> exec` runs in the frontend folder, so the config path is relative to it.
    const cfgName = releaseCfgRel ? toPosix(path.posix.relative(feRootRelForCmd, releaseCfgRel)) || path.posix.basename(releaseCfgRel) : null;
    if (missingBundle.length > 0 && !cfgName) {
      for (const m of missingBundle) problems.push({ rule: "I19-tauri-asset", file: m.file, message: `untracked Tauri ${m.kind} ${m.path} must be staged by a package step (needs a right-release config) before the desktop is packaged` });
    }

    const ov = info.manifestFacts.workspaceOverrides[ws.id] ?? { features: [], extraB: [], systems: [], onePass: false };
    // M1: every command of a Tauri workspace clears the bundle, per system.
    const wsSystems = ov.systems.length ? ov.systems : ws.isWindowsOnly ? ["windows"] : null;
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

    // A Tauri build without `tauri/custom-protocol` is cfg(dev): the binary loads its front end from the dev server, not the
    // embedded one, so it is not the app that packaging ships. Every cargo row of a Tauri workspace carries it (one feature
    // set, one set of artefacts), where a member of the workspace depends on `tauri`: Cargo refuses `tauri/<feature>` otherwise.
    const shipped = tauriHere.length > 0 && dependsOnTauri(info, closure) ? [TAURI_SHIPPED_FEATURE] : [];
    const features = [...new Set([...shipped, ...ov.features])];
    const feat = features.length ? ` --features ${features.join(",")}` : "";
    const cargo = (sub, rest) => `cargo ${sub} --workspace${feat} ${rest}`;
    const feDir = matchingTauri ? (feRootRelForCmd === "." ? "" : `${feRootRelForCmd}/`) : null;
    const fePkg = feDir === null ? null : readJson(path.join(info.repo, `${feDir}package.json`));
    const hasTs = Boolean(fePkg && (fePkg.devDependencies?.typescript || fePkg.dependencies?.typescript) && info.fileSet.has(`${feDir}tsconfig.json`));
    // No `--lib` where the workspace has no library target: Cargo refuses it.
    const libFlag = hasLib ? " --lib" : "";

    // `one_pass` lints while it compiles (the gate runs every step of the workspace under clippy-driver), so the
    // clippy row goes. Its compile row then has to cover what `clippy --all-targets` covered: examples and benches
    // are compiled by `--all-targets` only, so a workspace that has them gets it in place of `--lib --bins --tests`.
    const onePass = ov.onePass === true;
    if (onePass && ov.extraB.some((s) => /\bcargo\s+clippy\b/.test(stepCmd(s)))) {
      problems.push({ rule: "S7-one-pass", file: info.manifestFacts.sidecar ?? info.manifestFacts.configFile, message: `workspace ${ws.id}: onePass lints while it compiles, and an extraB clippy row lints the same crates again` });
    }
    const bRaw = [];
    if (hasTs) {
      if (!typechecks.has(feRootRelForCmd)) typechecks.set(feRootRelForCmd, frontendTypecheck(info, feRootRelForCmd, problems, Array.isArray(existing?.checks) ? existing.checks : []));
      const typecheck = typechecks.get(feRootRelForCmd);
      if (typecheck) {
        typecheck.allSystems ||= wsSystems === null;
        typecheck.systems ??= new Set();
        for (const system of wsSystems ?? []) typecheck.systems.add(system);
      }
    }
    if (!onePass) {
      // Clippy lints every path crate the build compiles, member or not. A workspace that patches a vendored copy of someone
      // else's code in by path would lint it under -D warnings, so it lints with --no-deps (which also skips its other path
      // crates outside the workspace). Without a patched crate an ordinary path dependency is the app's own code and stays linted.
      const patched = new Set(closure.crates.flatMap((crate) => {
        try { return Object.values(parseToml(info.readRepo(pjoin(crate, "Cargo.toml")) ?? "").patch ?? {}).flatMap((table) => Object.values(table ?? {})).map((spec) => spec?.path).filter((p) => typeof p === "string").map((p) => pjoin(crate, p)); } catch { return []; }
      }));
      const vendored = closure.crates.some((c) => !closure.members.has(c) && patched.has(c));
      bRaw.push(cargo("clippy", `--all-targets${vendored ? " --no-deps" : ""} --locked --release -- -D warnings`));
      // A separate clippy row today: the app owner may move it to `one_pass` once a planted-lint test proves equal coverage.
      onePassCandidates.push({ id: ws.id, dir: ws.dir, extraClippyRow: ov.extraB.some((s) => /\bcargo\s+clippy\b/.test(stepCmd(s))) });
    }
    bRaw.push(...ov.extraB);
    if (!ws.isQa) bRaw.push(cargo("test", onePass && hasExtraTargets ? "--locked --release --no-run --all-targets" : `--locked --release --no-run${libFlag} --bins --tests`));
    else bRaw.push(cargo("test", "--locked --release --no-run"));
    if (!ws.isQa && hasDocLib) bRaw.push(cargo("test", "--locked --release --doc"));

    // Package: stage the sidecars the commit lacks, then package (M1: staging is a package step, never a `b` step).
    const pkgSteps = [];
    if (matchingTauri && cfgName) {
      if (missingBundle.length > 0) {
        pkgSteps.push({ cmd: `${pnpmPrefix} right-release stage-sidecar --config ${cfgName} --target x86_64-pc-windows-msvc`, systems: ["windows"] });
        pkgSteps.push({ cmd: `${pnpmPrefix} right-release stage-sidecar --config ${cfgName} --target aarch64-apple-darwin`, systems: ["macos"] });
      }
      pkgSteps.push({ cmd: `${pnpmPrefix} right-release package --config ${cfgName} --platform win`, systems: ["windows"] });
      pkgSteps.push({ cmd: `${pnpmPrefix} right-release package --config ${cfgName} --platform mac`, systems: ["macos"] });
    }

    const buildRows = emit(cargo("build", "--locked --release"));

    workspaces.push({
      id: ws.id,
      kind: "cargo",
      dir: ws.dir,
      reads: collapseReads(wsReads),
      ...(wsSystems ? { systems: wsSystems } : {}),
      ...(onePass ? { one_pass: true } : {}),
      ...(setup.length ? { setup } : {}),
      b: bRaw.flatMap(emit),
      build: buildRows,
      ...(pkgSteps.length ? { package: pkgSteps } : {}),
      // S5: a QA harness is compiled here and run against the installed app elsewhere, so its tests row is explicitly empty.
      tests: ws.isQa ? [] : emit(cargo("test", `--locked --release --no-fail-fast${libFlag} --bins --tests`)),
    });
  }

  const preflightSetup = [];
  for (const [, typecheck] of [...typechecks].sort(([a], [b]) => a.localeCompare(b))) {
    if (!typecheck) continue;
    if (!typecheck.allSystems) typecheck.check.systems = ["windows", "macos", "linux"].filter((system) => typecheck.systems.has(system));
    if (checks.some((check) => check.id === typecheck.check.id)) problems.push({ rule: "GATE-typescript-preflight", file: "gate.json", message: `generated typecheck id ${typecheck.check.id} collides with another check; declare distinct frontend identities` });
    checks.push(typecheck.check);
    preflightSetup.push(typecheck.setup);
  }

  // Safe build-time env vars (NEVER auto-include secret-classified vars!)
  const envAllowed = new Set(info.manifestFacts.envAllow);
  const safeEnv = [...envAllowed].filter((n) => classifyBuildEnv(n) !== "secret").sort();

  const fps = info.manifestFacts.fingerprints.length ? info.manifestFacts.fingerprints : (Array.isArray(existing?.fingerprints) ? existing.fingerprints : []);
  let out = {
    ...(preflightSetup.length ? { setup: preflightSetup } : {}),
    ...(fps.length ? { fingerprints: fps } : {}),
    ...(safeEnv.length ? { env: safeEnv } : {}),
    checks,
    ...(workspaces.length ? { workspaces } : {}),
  };

  if (existing?.ci) out.ci = existing.ci;
  else if (info.manifestFacts.ciWorkflow) out.ci = { workflow: info.manifestFacts.ciWorkflow, ref: info.defaultBranch };
  out = preserveAppGate(existing, out, { excluded: info.manifestFacts.excludeWorkspaces, problems });

  // An override for a workspace this repository does not have changes nothing, so it is reported, not dropped.
  const known = new Set(activeWs.map((ws) => ws.id));
  for (const id of Object.keys(info.manifestFacts.workspaceOverrides)) {
    if (!known.has(id)) problems.push({ rule: "standard-overrides", file: info.manifestFacts.sidecar ?? info.manifestFacts.configFile, message: `workspaces.${id} names no workspace of this repository (it has ${[...known].sort().join(", ") || "none"})` });
  }
  onePassCandidates.sort((a, b) => (a.id < b.id ? -1 : a.id > b.id ? 1 : 0));
  return { gateJson: out, text: `${JSON.stringify(out, null, 2)}\n`, closureWarnings, problems, onePassCandidates };
}

// A package script may contain other commands, shell expansion or a product-specific argument.
// Convert only simple calls. Never widen the scope, drop a step or turn ci-only into ci.
function migratedGateCommand(command) {
  const cmd = command.trim();
  if (cmd === "rustright cargo test") return "rightkit-gate --to compile";
  const call = /^((?:pnpm\s+exec\s+)?)rightkit-(?:host-)?gate\s+(?:(?:--to(?:=|\s+))(check|preflight|compile|test|ci|ci-only)|(check))((?:\s+--(?:repo|commit|workspace)(?:=|\s+)[a-zA-Z0-9_./:@-]+)*)$/.exec(cmd);
  if (!call) return null;
  const [, prefix, target, alias, options] = call;
  const stage = target ?? alias;
  if ((stage === "ci" || stage === "ci-only") && options.includes("--workspace")) return null;
  return `${prefix}rightkit-gate --to ${stage === "check" ? "preflight" : stage === "test" ? "compile" : stage}${options}`;
}

// Compute full sync plan without touching disk.
export function planRepoSync(repo, { includeStandardFloor = false, syncGate = true, syncDoors = false } = {}) {
  const info = discoverRepo(repo);
  const actions = [];
  const blockers = [...info.manifestFacts.standardProblems];
  let onePassCandidates = [];

  // 1. rust-toolchain.toml
  if (info.workspaceRoots.length > 0) {
    // The root file always exists after sync: it carries the app's declared profile and targets.
    const tcTargets = [...new Set(["rust-toolchain.toml", ...info.toolchains.map((t) => t.file)])];
    for (const rel of tcTargets) {
      const want = toolchainTomlFor(rel, info.manifestFacts.toolchain);
      const current = readText(path.join(info.repo, rel));
      if (!sameToolchain(current, want)) {
        actions.push({ file: rel, kind: current === null ? "create" : "update", reason: `pin Rust ${CANONICAL_RUST_CHANNEL} with clippy+rustfmt and only the targets the app declares`, content: want });
      }
    }
  }

  // 2. Canonical K7 Cargo.toml [profile.release] hygiene
  const profileFiles = new Set(info.profileFindings.map((f) => f.file));
  for (const rel of [...profileFiles].sort()) {
    const current = readText(path.join(info.repo, rel)) ?? "";
    const next = normalizeCargoProfilesText(current);
    if (next !== current) {
      actions.push({ file: rel, kind: "update", reason: "normalize [profile.*] to canonical K7 [profile.release] (panic=unwind, strip=symbols)", content: next });
    }
  }

  // 3. gate.json
  // A deleted lock must not silently remove a workspace and its validation on the next sync.
  const existingGate = readJson(path.join(info.repo, "gate.json"));
  const missingLocks = [];
  if (syncGate) {
    const previous = new Set((Array.isArray(existingGate?.workspaces) ? existingGate.workspaces : []).map((w) => w?.dir ?? "."));
    for (const file of info.files) {
      if (path.posix.basename(file) !== "Cargo.toml" || isFixture(file)) continue;
      const dir = path.posix.dirname(file);
      if (info.fileSet.has(pjoin(dir, "Cargo.lock")) || info.manifestFacts.excludeWorkspaces.includes(dir)) continue;
      if (!previous.has(dir) && !/^\s*\[workspace\]/m.test(info.readRepo(file) ?? "")) continue;
      missingLocks.push({ rule: "R1-lock-missing", file, message: `commit ${pjoin(dir, "Cargo.lock")} before regenerating gate.json` });
    }
    blockers.push(...missingLocks);
  }
  if (syncGate && !missingLocks.length && (info.workspaceRoots.length > 0 || fs.existsSync(path.join(info.repo, "gate.json")))) {
    const { text, closureWarnings, problems, onePassCandidates: candidates } = renderGateJson(info, { includeStandardFloor });
    onePassCandidates = candidates;
    for (const w of closureWarnings) blockers.push({ rule: "G1-closure", message: w });
    blockers.push(...problems);
    const current = readText(path.join(info.repo, "gate.json"));
    // A checkout with core.autocrlf holds the committed LF file as CRLF; that is the same gate.json, not a change.
    if (!problems.length && current?.replace(/\r\n/g, "\n") !== text) {
      actions.push({ file: "gate.json", kind: current === null ? "create" : "update", reason: "sync canonical gate.json (transitive reads, setup outputs, S4/S7/K7)", content: text });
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
        const next = migratedGateCommand(item.cmd);
        if (!next) {
          blockers.push({ file: rel, rule: item.rule, message: `scripts.${item.script} cannot be safely converted to rightkit-gate. Keep its scope and required actions when migrating it.` });
          continue;
        }
        pkg.scripts[item.script] = next;
        changed = true;
      }
      if (changed) {
        actions.push({ file: rel, kind: "update", reason: "migrate gate scripts to rightkit-gate (--to preflight/compile/ci/ci-only)", content: `${JSON.stringify(pkg, null, 2)}\n` });
      }
    }
  }

  // P4: detect mixed --all-features across sibling workspaces in existing gate.json (Pulse issue #16).
  if (Array.isArray(existingGate?.workspaces) && existingGate.workspaces.length > 1) {
    const wsFlags = existingGate.workspaces.map((w) => {
      // Clippy rows seed no build artifact, so an --all-features lint row does not split crate seeding.
      const cmds = [...(w.b ?? []), ...(w.build ?? []), ...(w.tests ?? [])]
        .map((s) => (typeof s === "string" ? s : s?.cmd ?? ""))
        .filter((c) => !/\bcargo\s+clippy\b/.test(c));
      return { id: w.id, allFeatures: cmds.some((c) => /--all-features\b/.test(c)), plain: cmds.some((c) => /\bcargo\s+(?:clippy|build|test)\b/.test(c) && !/--all-features\b/.test(c)) };
    });
    const withAll = wsFlags.filter((w) => w.allFeatures).map((w) => w.id);
    const withoutAll = wsFlags.filter((w) => !w.allFeatures && w.plain).map((w) => w.id);
    if (withAll.length > 0 && withoutAll.length > 0) {
      blockers.push({ rule: "P4-feature-mismatch", file: "gate.json", message: `workspaces [${withAll.join(", ")}] use --all-features while [${withoutAll.join(", ")}] do not (breaks cross-workspace crate seeding)` });
    }
  }

  // Manual code / security blockers that sync cannot auto-rewrite safely
  for (const f of info.cargoConfigFindings) blockers.push({ rule: f.rule, file: f.file, message: f.message });
  for (const f of info.buildRsFindings) blockers.push({ rule: f.rule, file: f.file, message: f.message });
  for (const f of info.stagingFindings) blockers.push({ rule: f.rule, file: f.file, message: f.message });
  for (const f of info.workflowFindings) blockers.push({ rule: f.rule, file: f.file, message: f.message });
  for (const ev of info.envVars) {
    if (ev.classification === "secret") {
      blockers.push({ rule: "P0-4-secret-env", file: ev.files[0], message: `secret-like build-time env var ${ev.name} requires security classification before declaring` });
    } else if (!info.manifestFacts.envAllow.includes(ev.name)) {
      blockers.push({ rule: "I20-undeclared-env", file: ev.files[0], message: `undeclared build-time env var ${ev.name} (classify and add to right-release.config standard.env)` });
    }
  }

  return { info, actions, blockers, onePassCandidates, clean: actions.length === 0 && blockers.length === 0 };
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
