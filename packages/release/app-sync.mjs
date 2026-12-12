// Canonical RightKit application plumbing generator & drift checker (`right-release sync`).
// Pure zero-compile Node/ESM (P1-7: no bootstrap cycle). Reads app-owned facts from existing
// `right-release.config.*`, Cargo manifests, Tauri configs, and build scripts; renders or verifies
// standardized `gate.json`, `rust-toolchain.toml`, canonical K7 `[profile.release]` tables,
// `.cargo/config.toml` hygiene, and `package.json` door scripts without overwriting app-owned config.

import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { parse as parseToml } from "smol-toml";
import { CARGO_PROFILE_TEMPLATE, checkManifestProfiles, loadCargoProfileTemplate } from "./cargo-profile-contract.mjs";
import { defaultReleaseConfigFile, isJsonReleaseConfig } from "./release-config.mjs";

const PACKAGE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)));
export const STANDARD_VERSION = "2026-12-11.1";
export const CANONICAL_RUST_CHANNEL = "1.100.1";
export const CANONICAL_RUST_COMPONENTS = Object.freeze(["clippy", "rustfmt"]);
export const CANONICAL_TOOLCHAIN_TOML = `[toolchain]\nchannel = "${CANONICAL_RUST_CHANNEL}"\ncomponents = ["clippy", "rustfmt"]\n`;
export const CANONICAL_RELEASE_PROFILE = Object.freeze({ panic: "unwind", strip: "symbols" });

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

const toPosix = (p) => String(p).replace(/\\/g, "/").replace(/^\.\//, "").replace(/\/+$/, "") || ".";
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
    for (const key of Object.keys(ov)) if (!["features", "extraB", "systems"].includes(key)) problems.push(`${at}.${key} is not a key sync reads (features, extraB, systems)`);
    workspaceOverrides[id] = {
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
    // { [workspaceId]: { features: string[], extraB: (string|step)[], systems: string[] } }, validated above.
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

// Compute transitive local & patched path dependencies for one Cargo workspace root (P0-3).
// Uses `cargo metadata --locked --offline --format-version 1` (never `--no-deps`!).
function resolveWorkspaceReads(repo, wsDir, files) {
  const absWs = wsDir === "." ? repo : path.join(repo, wsDir);
  const manifestPath = path.join(absWs, "Cargo.toml");
  const reads = new Set();
  const warnings = [];
  const addInsideRepo = (absPath) => {
    const rel = toPosix(path.relative(repo, path.resolve(absPath)));
    if (!rel || rel === "." || rel.startsWith("..") || path.isAbsolute(rel)) return false;
    reads.add(rel);
    return true;
  };
  if (wsDir !== ".") reads.add(wsDir);
  else {
    for (const f of ["Cargo.toml", "Cargo.lock", "clippy.toml", "rust-toolchain.toml"]) {
      if (files.includes(f)) reads.add(f);
    }
  }

  let resolvedViaCargo = false;
  let hasDocLib = false;
  let hasTests = false;
  if (fs.existsSync(manifestPath)) {
    const r = spawnSync("cargo", ["metadata", "--locked", "--offline", "--format-version", "1", "--manifest-path", manifestPath], {
      cwd: absWs,
      encoding: "utf8",
      windowsHide: true,
      maxBuffer: 1 << 27,
    });
    if (r.status === 0 && r.stdout) {
      try {
        const meta = JSON.parse(r.stdout);
        resolvedViaCargo = true;
        const members = new Set(meta.workspace_members ?? []);
        for (const pkg of meta.packages ?? []) {
          if (!members.has(pkg.id)) continue;
          for (const t of pkg.targets ?? []) {
            const kinds = t.kind ?? [];
            if (t.doctest !== false && kinds.some((k) => k === "lib" || k === "rlib" || k === "proc-macro")) hasDocLib = true;
            if (kinds.includes("test")) hasTests = true;
          }
        }
        for (const pkg of meta.packages ?? []) {
          if (pkg.source !== null) continue; // crates.io or git dependency; tracked via Cargo.lock
          const pkgDir = path.dirname(pkg.manifest_path);
          if (!addInsideRepo(pkgDir)) {
            warnings.push(`workspace ${wsDir}: local package ${pkg.name} lives outside repository (${pkgDir})`);
          }
        }
      } catch (e) {
        warnings.push(`workspace ${wsDir}: cargo metadata JSON parse failed (${e.message})`);
      }
    } else {
      warnings.push(`workspace ${wsDir}: offline cargo metadata unavailable (${String(r.stderr ?? "").trim().split("\n")[0] || "exit " + r.status}); falling back to static TOML scan`);
    }
  }

  if (!resolvedViaCargo && fs.existsSync(manifestPath)) {
    const raw = readText(manifestPath) ?? "";
    try {
      const parsed = parseToml(raw);
      for (const m of parsed.workspace?.members ?? []) {
        if (typeof m === "string" && !m.includes("*")) addInsideRepo(path.join(absWs, m));
        else if (typeof m === "string") addInsideRepo(path.join(absWs, m.split("*")[0].replace(/\/$/, "")));
      }
    } catch { /* ignore */ }
    for (const m of raw.matchAll(/path\s*=\s*"([^"]+)"/g)) {
      addInsideRepo(path.join(absWs, m[1]));
    }
  }

  if (!resolvedViaCargo && fs.existsSync(manifestPath)) {
    // Static fallback over the workspace's own packages (its root package and declared members, never path
    // dependencies): a tracked src/lib.rs whose manifest does not set doctest = false, or a tests/*.rs.
    const wsPrefix = wsDir === "." ? "" : `${wsDir}/`;
    let members = [];
    try { members = (parseToml(readText(manifestPath) ?? "").workspace?.members ?? []).filter((m) => typeof m === "string"); } catch { /* ignore */ }
    const memberRe = (m) => new RegExp(`^${toPosix(path.posix.join(wsPrefix, m)).replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*/g, "[^/]+")}$`);
    const pkgDirs = new Set([wsDir === "." ? "." : wsDir]);
    for (const m of members) {
      const re = memberRe(m);
      for (const f of files) if (f.endsWith("/Cargo.toml") && re.test(path.posix.dirname(f))) pkgDirs.add(path.posix.dirname(f));
    }
    for (const dir of pkgDirs) {
      const pre = dir === "." ? "" : `${dir}/`;
      let lib = {};
      try { lib = parseToml(readText(path.join(repo, `${pre}Cargo.toml`)) ?? "").lib ?? {}; } catch { /* ignore */ }
      const types = Array.isArray(lib["crate-type"]) ? lib["crate-type"] : ["lib"];
      const doctestable = lib.doctest !== false && (lib["proc-macro"] === true || types.some((t) => t === "lib" || t === "rlib"));
      if (doctestable && files.includes(`${pre}${typeof lib.path === "string" ? toPosix(lib.path) : "src/lib.rs"}`)) hasDocLib = true;
      if (files.some((f) => f.startsWith(`${pre}tests/`) && /^[^/]+\.rs$/.test(f.slice(pre.length + 6)))) hasTests = true;
    }
  }

  // The root rust-toolchain.toml always (sync writes it in the same pass), and the nearest one and clippy.toml if present.
  reads.add("rust-toolchain.toml");
  for (const cand of [path.join(absWs, "rust-toolchain.toml"), path.join(repo, "clippy.toml")]) {
    if (fs.existsSync(cand)) addInsideRepo(cand);
  }

  return { reads: collapseReads(reads), resolvedViaCargo, hasDocLib, hasTests, warnings };
}

// Inspect Tauri configs, build.rs hazards, .cargo/config.toml, staging scripts, and compile-time env vars.
export function discoverRepo(repo) {
  const absRepo = path.resolve(repo);
  const files = trackedFiles(absRepo);
  const fileSet = new Set(files);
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
    const isQa = /(^|\/)(qa-e2e|native-e2e|qa\/steps)$/.test(dir);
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

  // Tauri configs & asset checks
  const tauriConfigs = [];
  for (const f of files.filter((p) => path.basename(p).startsWith("tauri.") && p.endsWith(".json") && !isFixture(p))) {
    const doc = readJson(path.join(absRepo, f));
    if (!doc) continue;
    capabilities.add("tauri-desktop");
    const baseDir = path.dirname(f);
    const frontendDist = doc.build?.frontendDist ?? doc.build?.distDir ?? null;
    const externalBin = Array.isArray(doc.bundle?.externalBin) ? doc.bundle.externalBin : [];
    const resources = doc.bundle?.resources ?? null;
    const untracked = [];
    if (frontendDist) {
      const relFd = toPosix(path.posix.normalize(path.posix.join(baseDir, frontendDist)));
      if (!files.some((p) => p === relFd || p.startsWith(`${relFd}/`))) untracked.push({ kind: "frontendDist", path: relFd });
    }
    for (const eb of externalBin) {
      const relEb = toPosix(path.posix.normalize(path.posix.join(baseDir, eb)));
      if (!files.some((p) => p.startsWith(relEb))) untracked.push({ kind: "externalBin", path: relEb });
    }
    if (resources && typeof resources === "object" && !Array.isArray(resources)) {
      for (const k of Object.keys(resources)) {
        const relPattern = toPosix(path.posix.normalize(path.posix.join(baseDir, k)));
        const hasGlob = /[*?]/.test(relPattern);
        let matched = false;
        if (hasGlob) {
          const re = new RegExp(`^${relPattern.replace(/[.+^${}()|[\]\\]/g, "\\$&").replace(/\*\*/g, ".*").replace(/\*/g, "[^/]*")}$`);
          matched = files.some((p) => re.test(p));
        } else {
          const clean = relPattern.replace(/\/+$/, "");
          matched = files.some((p) => p === clean || p.startsWith(`${clean}/`));
        }
        if (!matched) untracked.push({ kind: "resource", path: relPattern });
      }
    }
    tauriConfigs.push({ file: f, baseDir: toPosix(baseDir), frontendDist, externalBin, resources, untracked });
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

  // build.rs hazards (B1, B2, missing rerun-if-changed) & compile-time env vars (P0-4)
  const buildRsFindings = [];
  const watchedOutside = [];
  const envVarsFound = new Map();
  const recordEnv = (name, file) => {
    const kind = classifyBuildEnv(name);
    if (kind === "builtin") return;
    if (!envVarsFound.has(name)) envVarsFound.set(name, { name, classification: kind, files: [] });
    const entry = envVarsFound.get(name);
    if (!entry.files.includes(file) && entry.files.length < 5) entry.files.push(file);
  };

  for (const f of files.filter((p) => p.endsWith("build.rs") && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    const dir = path.dirname(f);
    if (/Command::new\s*\(\s*"git"|rev-parse|--git-dir|rerun-if-changed=[^"\n]*\.git\b/.test(raw)) {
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
      } else if (!rel.startsWith("..")) {
        watchedOutside.push({ buildRs: f, rel });
      }
    }
    for (const m of raw.matchAll(/(?:std::env::var(?:_os)?|env::var(?:_os)?)\s*\(\s*"([A-Z0-9_]+)"/g)) recordEnv(m[1], f);
  }

  for (const f of files.filter((p) => p.endsWith(".rs") && !p.endsWith("build.rs") && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    for (const m of raw.matchAll(/\b(?:option_)?env!\s*\(\s*"([A-Z0-9_]+)"/g)) recordEnv(m[1], f);
  }
  for (const f of files.filter((p) => /\.(?:ts|tsx|js|mjs)$/.test(p) && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    for (const m of raw.matchAll(/import\.meta\.env\.([A-Z0-9_]+)/g)) recordEnv(m[1], f);
  }

  // Staging scripts hardcoding target/release
  const stagingFindings = [];
  for (const f of files.filter((p) => /(^|\/)scripts\/.*\.(?:mjs|js|sh|ps1)$/.test(p) && !isFixture(p))) {
    const raw = readText(path.join(absRepo, f)) ?? "";
    if (/join\([^)]*"target"\s*,\s*"release"|target[\\/]release/.test(raw) && !/CARGO_TARGET_DIR|GATE_TARGET_DIR/.test(raw)) {
      stagingFindings.push({ file: f, rule: "G7-target-dir", message: "hardcodes target/release instead of reading CARGO_TARGET_DIR (crashes under Go gate)" });
    }
  }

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
    workspaceRoots,
    tauriConfigs,
    toolchains,
    profileFindings,
    cargoConfigFindings,
    buildRsFindings,
    watchedOutside,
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

// The root rust-toolchain.toml carries the profile and targets the app declares; nested ones stay canonical.
export function toolchainTomlFor(rel, toolchain = { profile: null, targets: [] }) {
  if (rel !== "rust-toolchain.toml") return CANONICAL_TOOLCHAIN_TOML;
  return [
    "[toolchain]",
    `channel = "${CANONICAL_RUST_CHANNEL}"`,
    ...(toolchain.profile ? [`profile = "${toolchain.profile}"`] : []),
    'components = ["clippy", "rustfmt"]',
    ...(toolchain.targets.length ? [`targets = [${toolchain.targets.map((t) => JSON.stringify(t)).join(", ")}]`] : []),
  ].join("\n") + "\n";
}

// Render canonical `gate.json` for a discovered repository.
export function renderGateJson(info, { includeStandardFloor = false } = {}) {
  const existing = readJson(path.join(info.repo, "gate.json"));
  const excludeSet = new Set(info.manifestFacts.excludeWorkspaces);
  const activeWs = info.workspaceRoots.filter((w) => !excludeSet.has(w.dir) && !excludeSet.has(w.id));

  const checks = [];
  if (includeStandardFloor) checks.push({ id: "standard", standard: true });

  const workspaces = [];
  const closureWarnings = [];
  const problems = [];
  for (const ws of activeWs) {
    const { reads, warnings, hasDocLib, hasTests } = resolveWorkspaceReads(info.repo, ws.dir, info.files);
    closureWarnings.push(...warnings);
    const readSet = new Set(reads);

    // A build.rs's watched files belong to the workspace that compiles it: its folder is in this workspace's reads.
    for (const w of info.watchedOutside) {
      if (reads.some((r) => w.buildRs === r || w.buildRs.startsWith(`${r}/`))) readSet.add(w.rel);
    }
    const extraReads = info.manifestFacts.extraReads[ws.id];
    for (const extra of Array.isArray(extraReads) ? extraReads : []) readSet.add(extra);
    if (info.manifestFacts.sidecar) readSet.add(info.manifestFacts.sidecar);

    const wsReads = collapseReads(readSet);
    checks.push({
      id: `fmt-${ws.id}`,
      dir: ws.dir,
      reads: wsReads,
      cmd: "cargo fmt --all -- --check",
    });

    // Build Tauri frontend setup if this workspace has a Tauri config with untracked frontendDist
    const setup = [];
    const matchingTauri = info.tauriConfigs.find(
      (t) => t.baseDir === ws.dir || t.baseDir === (ws.dir === "." ? "src-tauri" : `${ws.dir}/src-tauri`),
    );
    if (matchingTauri && matchingTauri.frontendDist) {
      const feRootRel = toPosix(path.posix.normalize(path.posix.join(matchingTauri.baseDir, "..")));
      const fePrefix = feRootRel === "." ? "" : `${feRootRel}/`;
      const relToWs = toPosix(path.posix.relative(ws.dir === "." ? "." : ws.dir, feRootRel));
      const pnpmDirFlag = relToWs === "." ? "" : `--dir ${relToWs} `;
      const feReads = info.files.filter((f) => f.startsWith(fePrefix) && FRONTEND_FILE.test(f.slice(fePrefix.length)));
      for (const d of ["src", "public"]) if (info.files.some((f) => f.startsWith(`${fePrefix}${d}/`))) feReads.push(`${fePrefix}${d}`);
      feReads.sort();
      for (const r of feReads) readSet.add(r);
      const distRelToWs = toPosix(path.posix.relative(ws.dir === "." ? "." : ws.dir, toPosix(path.posix.normalize(path.posix.join(matchingTauri.baseDir, matchingTauri.frontendDist)))));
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

    // Detect if this Tauri workspace has a right-release.config.{mjs,json} for sidecar staging & packaging.
    let releaseCfgRel = null;
    if (matchingTauri) {
      const feRootRel = toPosix(path.posix.normalize(path.posix.join(matchingTauri.baseDir, "..")));
      const fePrefix = feRootRel === "." ? "" : `${feRootRel}/`;
      for (const cand of [`${fePrefix}right-release.config.mjs`, `${fePrefix}right-release.config.json`, "right-release.config.mjs", "right-release.config.json"]) {
        if (info.files.includes(cand)) { releaseCfgRel = cand; break; }
      }
      if (releaseCfgRel) readSet.add(releaseCfgRel);
    }

    const hasUntrackedSidecars = Boolean(
      matchingTauri && matchingTauri.untracked.some((u) => u.kind === "externalBin" || u.kind === "resource"),
    );
    const feRootRelForCmd = matchingTauri ? toPosix(path.posix.normalize(path.posix.join(matchingTauri.baseDir, ".."))) : ".";
    const relFeFromWs = toPosix(path.posix.relative(ws.dir === "." ? "." : ws.dir, feRootRelForCmd));
    const pnpmPrefix = relFeFromWs === "." ? "pnpm exec" : `pnpm --dir ${relFeFromWs} exec`;
    // `pnpm --dir <frontend> exec` runs in the frontend folder, so the config path is relative to it.
    const cfgName = releaseCfgRel ? toPosix(path.posix.relative(feRootRelForCmd, releaseCfgRel)) || path.posix.basename(releaseCfgRel) : null;

    const bSteps = [];
    if (hasUntrackedSidecars && cfgName) {
      // Stage Cargo sidecars and pinned runtime assets inside `b` (never `setup`, which refuses Rust compiles)
      // BEFORE compiling the Tauri workspace so `tauri-build` finds every externalBin/resource and compiles once.
      bSteps.push({ cmd: `${pnpmPrefix} right-release stage-sidecar --config ${cfgName} --target x86_64-pc-windows-msvc`, systems: ["windows"] });
      bSteps.push({ cmd: `${pnpmPrefix} right-release stage-sidecar --config ${cfgName} --target aarch64-apple-darwin`, systems: ["macos"] });
    }
    const ov = info.manifestFacts.workspaceOverrides[ws.id] ?? { features: [], extraB: [], systems: [] };
    const feat = ov.features.length ? ` --features ${ov.features.join(",")}` : "";
    const cargo = (sub, rest) => `cargo ${sub} --workspace${feat} ${rest}`;
    const feDir = matchingTauri ? (feRootRelForCmd === "." ? "" : `${feRootRelForCmd}/`) : null;
    const fePkg = feDir === null ? null : readJson(path.join(info.repo, `${feDir}package.json`));
    const hasTs = Boolean(fePkg && (fePkg.devDependencies?.typescript || fePkg.dependencies?.typescript) && info.files.includes(`${feDir}tsconfig.json`));
    if (hasTs) bSteps.push(`${pnpmPrefix} tsc --noEmit`);
    bSteps.push(cargo("clippy", "--all-targets --locked --release -- -D warnings"));
    for (const step of ov.extraB) bSteps.push(step);
    if (!ws.isQa) bSteps.push(cargo("test", "--locked --release --no-run --lib --bins --tests"));
    else if (hasTests) bSteps.push("cargo test --workspace --locked --release --no-run");
    if (!ws.isQa && hasDocLib) bSteps.push(cargo("test", "--locked --release --doc"));

    const pkgSteps = [];
    if (matchingTauri && cfgName) {
      pkgSteps.push({ cmd: `${pnpmPrefix} right-release package --config ${cfgName} --platform win`, systems: ["windows"] });
      pkgSteps.push({ cmd: `${pnpmPrefix} right-release package --config ${cfgName} --platform mac`, systems: ["macos"] });
    }

    const wsEntry = {
      id: ws.id,
      dir: ws.dir,
      reads: collapseReads(readSet),
      ...(ov.systems.length ? { systems: ov.systems } : ws.isWindowsOnly ? { systems: ["windows"] } : {}),
      ...(setup.length ? { setup } : {}),
      b: bSteps,
      build: [cargo("build", "--locked --release")],
      ...(pkgSteps.length ? { package: pkgSteps } : {}),
      ...(ws.isQa ? {} : { tests: [cargo("test", "--locked --release --no-fail-fast --lib --bins --tests")] }),
    };
    workspaces.push(wsEntry);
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

  // An override for a workspace this repository does not have changes nothing, so it is reported, not dropped.
  const known = new Set(activeWs.map((ws) => ws.id));
  for (const id of Object.keys(info.manifestFacts.workspaceOverrides)) {
    if (!known.has(id)) problems.push({ rule: "standard-overrides", file: info.manifestFacts.sidecar ?? info.manifestFacts.configFile, message: `workspaces.${id} names no workspace of this repository (it has ${[...known].sort().join(", ") || "none"})` });
  }
  return { gateJson: out, text: `${JSON.stringify(out, null, 2)}\n`, closureWarnings, problems };
}

// Compute full sync plan without touching disk.
export function planRepoSync(repo, { includeStandardFloor = false, syncGate = true, syncDoors = false } = {}) {
  const info = discoverRepo(repo);
  const actions = [];
  const blockers = [...info.manifestFacts.standardProblems];

  // 1. rust-toolchain.toml
  if (info.workspaceRoots.length > 0) {
    // The root file always exists after sync: it carries the app's declared profile and targets.
    const tcTargets = [...new Set(["rust-toolchain.toml", ...info.toolchains.map((t) => t.file)])];
    for (const rel of tcTargets) {
      const want = toolchainTomlFor(rel, info.manifestFacts.toolchain);
      const current = readText(path.join(info.repo, rel));
      if (current !== want) {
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
  if (syncGate && info.workspaceRoots.length > 0) {
    const { text, closureWarnings, problems } = renderGateJson(info, { includeStandardFloor });
    for (const w of closureWarnings) blockers.push({ rule: "G1-closure", message: w });
    blockers.push(...problems);
    const current = readText(path.join(info.repo, "gate.json"));
    if (current !== text) {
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
        if (/--to\s+check\b/.test(item.cmd)) { pkg.scripts[item.script] = "rightkit-gate --to check"; changed = true; }
        else if (/--to\s+(?:compile|test)\b|rustright\s+cargo\s+test/.test(item.cmd)) { pkg.scripts[item.script] = "rightkit-gate --to compile"; changed = true; }
        else if (/--to\s+ci\b/.test(item.cmd)) { pkg.scripts[item.script] = "rightkit-gate --to ci"; changed = true; }
      }
      if (changed) {
        actions.push({ file: rel, kind: "update", reason: "migrate dead door scripts to rightkit-gate (--to check/compile/ci)", content: `${JSON.stringify(pkg, null, 2)}\n` });
      }
    }
  }

  // P4: detect mixed --all-features across sibling workspaces in existing gate.json (Pulse issue #16).
  const existingGate = readJson(path.join(info.repo, "gate.json"));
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
  for (const tc of info.tauriConfigs) {
    for (const u of tc.untracked) {
      if (u.kind !== "frontendDist") {
        blockers.push({ rule: "I19-tauri-asset", file: tc.file, message: `untracked Tauri ${u.kind} ${u.path} must be built/staged before desktop compile` });
      }
    }
  }

  return { info, actions, blockers, clean: actions.length === 0 && blockers.length === 0 };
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
