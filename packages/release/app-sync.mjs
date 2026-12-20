// Canonical RightKit application plumbing generator & drift checker (`right-release sync`).
// Pure zero-compile Node/ESM (P1-7: no bootstrap cycle). Reads app-owned facts from existing
// `right-release.config.*`, Cargo manifests, Tauri configs, and build scripts; renders or verifies
// `rust-toolchain.toml`, canonical K7 `[profile.release]` tables, `.cargo/config.toml` hygiene, and `package.json`
// door scripts without overwriting app-owned config.
//
// `gate.json` is retired: the Go gate discovers a repository natively and reads `.gate.toml` overrides, so sync
// neither renders nor updates one. A repository that still has a `gate.json` gets a `GATE-retired` blocker; sync never
// writes it. Nothing here runs Cargo: everything is read from the committed files, so the output is the same on every
// machine.

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { spawnSync } from "node:child_process";
import { loadTomlParse } from "./toml-parser.mjs";
import { releaseStageAdvice } from "./gate/release-stage.mjs";
import { CARGO_PROFILE_TEMPLATE, checkManifestProfiles, loadCargoProfileTemplate } from "./cargo-profile-contract.mjs";
import { defaultReleaseConfigFile, isJsonReleaseConfig } from "./release-config.mjs";

const parseToml = loadTomlParse();
export const STANDARD_VERSION = "2026-12-11.1";
export const CANONICAL_RUST_CHANNEL = "1.100.1";
export const CANONICAL_RUST_COMPONENTS = Object.freeze(["rustfmt", "clippy"]);
export const CANONICAL_TOOLCHAIN_TOML = `[toolchain]\nchannel = "${CANONICAL_RUST_CHANNEL}"\ncomponents = ["rustfmt", "clippy"]\n`;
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
const FIXTURE_DIR_PATTERN = /(^|\/)(?:fixtures?|testdata|examples?|vendor|archive|out|node_modules|target|\.work|\.factory-work|\.sandbox|dogfood|fixture-app|sample-app|probes|spikes|ci\/consumers|gate-acceptance\/live-fixture)\//;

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
const RUST_TARGET = /^[a-z0-9][a-z0-9_.]*(?:-[a-z0-9_.]+)+$/;
// Keys the sidecar carried while sync rendered gate.json. The Go gate reads `.gate.toml`, so none of them is read now;
// one still present is reported rather than silently ignored.
const RETIRED_STANDARD_KEYS = Object.freeze(["workspaces", "fingerprints", "extraReads", "excludeWorkspaces", "ciWorkflow"]);

export function readAppManifestFacts(repo) {
  const configFile = defaultReleaseConfigFile(repo);
  const hasCfg = fs.existsSync(path.join(repo, configFile));
  const side = readJson(path.join(repo, STANDARD_SIDECAR));
  const legacy = hasCfg && isJsonReleaseConfig(configFile) ? (readJson(path.join(repo, configFile)) ?? {}).standard : null;
  const std = side ?? legacy ?? {};
  const arr = (v) => (Array.isArray(v) ? v : []);
  // These values are written into rust-toolchain.toml. One that is not what its place takes is left out and
  // reported; sync never writes it.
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
  const tc = table(std.toolchain, "toolchain");
  let profile = null;
  if (tc.profile !== undefined && tc.profile !== null) {
    if (STANDARD_TOOLCHAIN_PROFILES.includes(tc.profile)) profile = tc.profile;
    else problems.push(`toolchain.profile is ${JSON.stringify(tc.profile)}; rustup has ${STANDARD_TOOLCHAIN_PROFILES.join(", ")}`);
  }
  for (const key of RETIRED_STANDARD_KEYS) {
    if (std[key] !== undefined) problems.push(`${key} is retired: it only fed gate.json, which is retired (the Go gate reads .gate.toml); sync no longer reads it, so remove it`);
  }
  return {
    configFile: hasCfg ? configFile : null,
    sidecar: side ? STANDARD_SIDECAR : null,
    capabilities: arr(std.capabilities),
    envAllow: arr(std.env),
    toolchain: { profile, targets: list(tc.targets, "toolchain.targets", (t) => typeof t === "string" && RUST_TARGET.test(t), "a Rust target name") },
    standardProblems: problems.map((message) => ({ rule: "standard-overrides", file: source, message })),
  };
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
    // QA harnesses: compiled here (lint and test --no-run), run against the installed app elsewhere.
    const isQa = /(^|\/)(qa-e2e|native-e2e|qa-steps|qa\/steps)$/.test(dir) || /-e2e$/.test(dir);
    const hasWasm = /\bwasm-bindgen\b/.test(raw) || /(^|\/)wasm$/.test(dir);
    workspaceRoots.push({
      id: dir === "." ? "root" : dir.replace(/\/src-tauri$/, "").replace(/[^a-zA-Z0-9]+/g, "-").replace(/^-|-$/g, "") || "root",
      dir,
      isQa,
      hasWasm,
    });
  }

  if (workspaceRoots.length > 0) capabilities.add("rust-engine");
  if (workspaceRoots.some((w) => w.hasWasm)) capabilities.add("wasm");
  if (workspaceRoots.some((w) => w.isQa)) capabilities.add("e2e");
  if (files.some((f) => path.basename(f) === "Package.swift" && !isFixture(f))) capabilities.add("swift");
  if (files.some((f) => f.endsWith("go.mod") && !isFixture(f))) capabilities.add("go");

  // A readable Tauri config makes the app a tauri-desktop one.
  for (const f of files.filter((p) => path.basename(p).startsWith("tauri.") && p.endsWith(".json") && !isFixture(p))) {
    if (readJson(path.join(absRepo, f))) capabilities.add("tauri-desktop");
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
      const advice = releaseStageAdvice(/\brightkit-(?:host-)?gate\s+--to(?:=|\s+)(\S+)/.exec(v)?.[1]);
      if (advice || /\brightkit-host-gate\b|\brustright\s+cargo\b|\brightkit-gate\s+(?:--to(?:=|\s+))?check(?=\s|$)(?!\s+--list\b)/.test(v)) {
        doorFindings.push({ file: f, script: k, cmd: v, rule: "I1-dead-door", ...(advice ? { advice } : {}) });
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

// Mobile apps can have release configs too. Identify desktop packages from
// tracked paths without executing any app's JavaScript config.
function desktopPackages(files) {
  const tracked = new Set(files.filter((file) => !isFixture(file)));
  const tauri = [...tracked].filter((file) => /(^|\/)src-tauri\/tauri\.conf\.json$/.test(file));
  const manifests = new Set();
  for (const file of tracked) {
    if (!/(^|\/)right-release\.config\.(json|mjs)$/.test(file)) continue;
    const dir = path.posix.dirname(file);
    const manifest = path.posix.join(dir, "package.json");
    if (tracked.has(manifest) && tauri.some((name) => dir === "." || name.startsWith(dir + "/"))) manifests.add(manifest);
  }
  return manifests;
}

// The seal uses raw byte digests. A clean Git checkout with core.autocrlf
// can otherwise give a Windows producer different bytes from the Git blob.
function planLockfileAttributes(root, actions, blockers) {
  const file = ".gitattributes";
  const block = (name, message) => blockers.push({ rule: "R38", file: name, message });
  const list = spawnSync("git", ["-C", root, "ls-files", "--eol", "-z", "--", ":(glob)**/Cargo.lock", ":(glob)**/pnpm-lock.yaml"], {
    encoding: "utf8", windowsHide: true, maxBuffer: 1 << 24,
  });
  if (list.status !== 0) return block(file, "cannot read tracked lockfile attributes");
  const missing = new Set();
  for (const entry of list.stdout.split("\0").filter(Boolean)) {
    const tab = entry.indexOf("\t");
    const name = entry.slice(tab + 1);
    const fields = entry.slice(0, tab).trim().split(/\s+/);
    if (tab < 0 || !/^i\/(lf|none)$/.test(fields[0])) {
      block(name, "expected a tracked LF lockfile. Check the source bytes before migration.");
    } else if (fields.includes("attr/-text") || fields.includes("eol=lf") || fields.includes("attr/eol=lf")) {
      if (fields[1] !== `w/${fields[0].slice(2)}`) block(name, "checkout differs from the selected line endings. Preserve local work and use a fresh checkout.");
    } else if (fields.some((s) => s.endsWith("eol=crlf"))) {
      block(name, "explicit CRLF rule conflicts with byte-identical release locks");
    } else missing.add(path.posix.basename(name));
  }
  if (!missing.size) return;
  const dest = path.join(root, file);
  const st = fs.lstatSync(dest, { throwIfNoEntry: false });
  if (st && !st.isFile()) return block(file, "expected a regular Git attributes file");
  const before = st ? fs.readFileSync(dest, "utf8") : "";
  const lines = [...missing].sort().map((name) => `${name} text eol=lf`);
  if (lines.some((line) => before.split(/\r?\n/).includes(line))) return block(file, "a nested or local attribute overrides the root lockfile rule");
  const prefix = before && !before.endsWith("\n") ? before + "\n" : before;
  actions.push({ file, kind: st ? "update" : "create", reason: "preserve lockfile bytes across desktop checkouts",
    content: prefix + lines.join("\n") + "\n" });
}

// Only retire standalone aliases. A compound command or custom release
// requires review before changing any file in the repo.
export function planDesktopSync(repo) {
  const root = path.resolve(repo);
  const info = { repo: root, name: path.basename(root), capabilities: ["desktop"] };
  const actions = [], blockers = [];
  const block = (file, message) => blockers.push({ rule: "R5", file, message });
  const manifests = desktopPackages(trackedFiles(root));
  if (!manifests.size) block("package.json", "no tracked desktop package beside a release config");
  else planLockfileAttributes(root, actions, blockers);
  for (const file of manifests) {
    const dest = path.join(root, file);
    if (!fs.lstatSync(dest, { throwIfNoEntry: false })?.isFile() || path.relative(fs.realpathSync(root), fs.realpathSync(dest)).split(path.sep).join("/") !== file) {
      block(file, "expected a regular manifest inside the app");
      continue;
    }
    const pkg = readJson(dest);
    if (!pkg || typeof pkg !== "object" || Array.isArray(pkg) || ("scripts" in pkg && (!pkg.scripts || typeof pkg.scripts !== "object" || Array.isArray(pkg.scripts)))) {
      block(file, "expected a JSON package with an optional scripts object");
      continue;
    }
    const commands = Object.entries(pkg.scripts ?? {});
    const removed = [];
    for (const [key, value] of commands) {
      if (typeof value !== "string") { block(file, `scripts.${key} must be a string`); continue; }
      const command = value.trim().replace(/^pnpm\s+exec\s+/, "");
      if (/^rightkit-(?:host-)?gate (?:install-hook|check|--to(?:=| )(?:check|preflight|test|compile|ci|ci-only))$/.test(command)
        || /^rustright cargo test(?: --manifest-path Cargo\.toml)?$/.test(command)
        || /^rightkit-(?:host-)?gate --to(?:=| )(?:package|qualify|release|dev) --platform (?:mac|win)(?: --tier (?:patch|update))?$/.test(command)
        || /^right-release (?:qa --stage installed|build|upload(?: --config right-release\.config\.(?:mjs|json))?) --platform (?:mac|win)(?: --tier (?:patch|update))?$/.test(command)) {
        removed.push(key);
      } else if (/\brightkit-(?:host-)?gate\b|\brustright(?:\.exe)?\s+cargo\b|\bgate(?:\.exe)?\s+(?:build|ci|preflight|remote)\b|\bright-release(?:\.cmd|\.mjs)?\s+(?:build|build-app|package|qualify|ship|qa|release|upload|publish-update)(?=\s|$|[;&|])/i.test(command.replace(/["']/g, ""))) {
        block(file, `scripts.${key} contains a custom release or gate command. Preserve its scope when retiring it.`);
      }
    }
    // The retired template's aggregate only chained the two aliases. Keep the independent E2E command.
    if (removed.includes("test:rust") && pkg.scripts.test === "pnpm run test:rust && pnpm run test:e2e" && pkg.scripts["test:e2e"]) removed.push("test");
    for (const [key, value] of commands) {
      if (removed.includes(key) || typeof value !== "string") continue;
      for (const call of value.replace(/["']/g, "").matchAll(/\b(?:pnpm|npm|yarn)\s+(?:run(?:-script)?\s+)?([\w:.-]+)/g)) {
        if (removed.includes(call[1])) block(file, `scripts.${key} still calls scripts.${call[1]}`);
      }
    }
    if (!removed.length) continue;
    for (const key of removed) delete pkg.scripts[key];
    if (!Object.keys(pkg.scripts).length) delete pkg.scripts;
    actions.push({ file, kind: "update", reason: `retire app aliases: ${removed.join(", ")}`, content: `${JSON.stringify(pkg, null, 2)}\n` });
  }
  return { info, actions: blockers.length ? [] : actions, blockers, clean: !actions.length && !blockers.length };
}

// Compute full sync plan without touching disk.
export function planRepoSync(repo, { syncDoors = false } = {}) {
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

  // 3. gate.json is retired. Sync never updates it: one that is still here is a problem to remove, not a file to write.
  if (fs.existsSync(path.join(info.repo, "gate.json"))) {
    blockers.push({ rule: "GATE-retired", file: "gate.json", message: "gate.json is retired (the Go gate reads .gate.toml); sync does not update it, delete it" });
  }

  // 4. Optional package.json door script sync (R1-R3)
  if (syncDoors && info.doorFindings.length > 0) {
    const desktop = desktopPackages(info.files);
    const byFile = new Map();
    for (const d of info.doorFindings) {
      if (!byFile.has(d.file)) byFile.set(d.file, []);
      byFile.get(d.file).push(d);
    }
    for (const [rel, items] of byFile.entries()) {
      const pkg = readJson(path.join(info.repo, rel));
      if (!pkg?.scripts) continue;
      // A generic workspace can own scoped CI commands. A desktop consumer
      // with a release dependency must never regenerate app wrappers.
      if (desktop.has(rel) && (pkg.dependencies?.["@rightkit/release"] || pkg.devDependencies?.["@rightkit/release"])) {
        for (const item of items) blockers.push({ file: rel, rule: "R5", message: `scripts.${item.script} belongs to a desktop app. Review right-release sync --desktop --plan.` });
        continue;
      }
      let changed = false;
      for (const item of items) {
        const next = migratedGateCommand(item.cmd);
        if (!next) {
          blockers.push({ file: rel, rule: item.rule, message: item.advice
            ? `scripts.${item.script} selects a retired release stage. For this script, ${item.advice}.`
            : `scripts.${item.script} cannot be safely converted to rightkit-gate. Keep its scope and required actions when migrating it.` });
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
