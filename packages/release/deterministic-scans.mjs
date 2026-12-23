import crypto from "node:crypto";
import fs from "node:fs";
import { recordLockChild } from "./snapshot.mjs";
import { skipFromSpec } from "./path-skip.mjs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawn as spawnChild, spawnSync } from "./background-process.mjs";
import { checkAdvisoryExceptions } from "./advisory-exceptions.mjs";
import { crateRunsOn, crossCompileEnv, oneOutput, scopedCrossTargets } from "./cross-targets.mjs";
import { allFeatureNamesOf, declaredFeatureNames, effectiveCrateFeatures, featureCoverageProblems } from "./feature-coverage.mjs";
import { CLIPPY_UNIVERSAL_FEATURE_FLAGS, allFeaturesCheckIsRedundant, canonicalJson, clippyBatchPlan, clippySelectionOf, digestScanSet, requiredScanIds, rustCoverageSets, rustCratePlan, rustScanId } from "./scan-digest.mjs";
import { unlintedFeatures } from "./feature-sets.mjs";
import { reach } from "./lock-graph.mjs";
import { cargoManifestState } from "./cargo-manifest-text.mjs";
import { GRADLE_BUILD_FILE, gradleLockProblems, gradleOwnerOf } from "./gradle-lock.mjs";
import { PYTHON_LOCK_FILE, pythonLockProblems } from "./python-lock.mjs";
import { lockOwnerOf, packageLockProblems, xcodeProjectLockProblems } from "./swift-lock.mjs";
import { LAUNCH_GUARD_IMPORT } from "./class-a-launch-guard.mjs";
import { advisoryCacheRoot, ensureAdvisoryDb, prepareDenyOverlay, readAdvisoryPin } from "./advisory-db.mjs";
import { ghsaFindings } from "./ghsa-audit.mjs";
import { OutdatedUnavailableError, resolveOutdatedBin } from "./outdated-command.mjs";
import { SCAN_TOKEN_ENV, readLedger, scanTokenOf, unclaimedLedgers } from "./cargo-ledger.mjs";
import { ADMISSION_POLL_MS, CARRIED_CANCEL_GRACE_MS, createRunClock, createStatusPoller, watchBrokerAdmission } from "./broker-admission.mjs";
import { CANCEL_WAIT_ENV, operationDeadlineEnv } from "./broker-admission.mjs";
import { explainWindowsPnpm, pnpmVersionAnswerAsync } from "./snapshot-dependency-reuse.mjs";
import { crateFeatureContextDigest, stripSelectors } from "./cargo-selection.mjs";
import { brokerAdmissionProbeOutcome, hasMacReleaseTarget, qaRunnerVersionProblems, rightkitFeedAndLintTableProblems, signingReadinessOutcome, signingReceiptInSnapshotProblems } from "./f7-class-a-checks.mjs";
import { BUILD_CONTROL_PROTOCOL } from "./seam-broker.mjs";
import { CLASS_A_ENV, NOT_EXECUTED_EXIT, RECEIPT_NONCE_ENV, classifyToolDeath, contractJobTag, judgeSeamOutcome, normalizeWorkspace, recordContractJob, seamEnv, seamSettled, verdictForRun } from "./gate-seam.mjs";

export const SCAN_RESULT_SCHEMA = "rightkit.deterministic-scans/1";
const BROKER_PROTOCOL_KEY_PART = `broker-protocol:${BUILD_CONTROL_PROTOCOL}`;
export const seamRunState = { rows: 0, unsettled: 0, open: 0 };
export const CHECKER_CLOSURE_FILES = Object.freeze([
  "./advisory-db.mjs",
  "./advisory-exceptions.mjs",
  "./background-process.mjs",
  "./broker-admission.mjs",
  "./broker-client.mjs",
  "./cargo-ledger.mjs",
  "./cargo-manifest-text.mjs",
  "./cargo-selection.mjs",
  "./class-a-launch-guard.mjs",
  "./cross-targets.mjs",
  "./dependency-identity.mjs",
  "./deterministic-scans.mjs",
  "./disk-policy.mjs",
  "./f7-class-a-checks.mjs",
  "./feature-coverage.mjs",
  "./feature-sets.mjs",
  "./gate-seam.mjs",
  "./gate-serve.mjs",
  "./ghsa-audit.mjs",
  "./gradle-lock.mjs",
  "./invoked-directly.mjs",
  "./lock-graph.mjs",
  "./managed-root-guard.mjs",
  "./managed-roots.mjs",
  "./outdated-command.mjs",
  "./path-skip.mjs",
  "./python-lock.mjs",
  "./resident-answers.mjs",
  "./rustright-names.mjs",
  "./scan-digest.mjs",
  "./seam-broker.mjs",
  "./secret-scan-thread.mjs",
  "./secret-scan.mjs",
  "./snapshot-changes.mjs",
  "./snapshot-dependency-reuse.mjs",
  "./snapshot-git.mjs",
  "./snapshot-identity.mjs",
  "./snapshot-root-config.mjs",
  "./snapshot.mjs",
  "./swift-lock.mjs",
  "./toml-parser.mjs",
  "./tool-version-memo.mjs",
]);
export const checkerIdentityOf = (name, sourceHashHex) => `${name}#${String(sourceHashHex).slice(0, 16)}`;
export const CHECKER_IDENTITY = (() => {
  try {
    const h = crypto.createHash("sha256");
    for (const f of CHECKER_CLOSURE_FILES) { h.update(f); h.update("\0"); h.update(fs.readFileSync(new URL(f, import.meta.url))); h.update("\0"); }
    return checkerIdentityOf("checker", h.digest("hex"));
  } catch { return null; }
})();
export const CHECKER_VERSION = CHECKER_IDENTITY;
export const SCAN_CLASS = Object.freeze({ A: "A", B: "B" });
export const UNOBSERVED_NESTED_CARGO_NOTE = "cargo calls that a build script makes through $CARGO are unobserved: cargo hands build scripts its own path, not the gate's wrapper, so they are not in the cargo ledger; they inherit the parent's bound CARGO_TARGET_DIR, and the per-scan sentinel and the after-compile snapshot verify are the backstops";

const PROBE_LEDGER_TOKEN = scanTokenOf("tool-probe");

export const CLASS_A_SCAN_PREFIXES = Object.freeze([
  "rustfmt", "node-check", "json-parse", "toml-parse", "yaml-parse", "ownership-catalog",
  "actionlint", "shellcheck", "pnpm-lockfile", "swift-lock", "gradle-lock", "python-lock", "pnpm-audit", "cargo-metadata", "cargo-deny", "cargo-audit", "cargo-package-list",
  "changelog-version", "license", "secret-scan", "path-policy", "advisory-exceptions", "suite-api", "build-helpers",
  "tsc", "eslint", "biome", "oxlint", "generated-docs",
  "ghsa-audit", "dependency-freshness", "feature-coverage",
  "qa-runner-version", "signing-receipt-in-snapshot", "rightkit-version-feed", "signing-notary-readiness", "broker-admission-probe",
]);
export const CLASS_B_SCAN_PREFIXES = Object.freeze([
  "clippy", "check", "check-all-features", "check-features", "check-dependent", "doc", "swift-typecheck", "swift-build",
]);
export const TEST_SCAN_CLASS = Object.freeze({ "test:rust": "B", "test:rust-serial": "B", "test:npm": "B" });

export function deterministicScansEnabled(config) {
  return config?.deterministicScans?.enabled === true;
}

const PROBE_ANSWERS = new WeakMap();
const probeAnswersOf = (spawnFn) => { if (typeof spawnFn !== "function") return new Map(); let m = PROBE_ANSWERS.get(spawnFn); if (!m) { m = new Map(); PROBE_ANSWERS.set(spawnFn, m); } return m; };

export const PROBE_RECORD = "rightkit.tool-probe/1";
const defaultStat = (f) => fs.statSync(f);
export function shimTarget(text) {
  const s = String(text ?? "");
  if (/%~/.test(s)) return null;
  const found = [...s.matchAll(/"([A-Za-z]:\\[^"%\r\n]+\.exe)"/gi)].map((m) => m[1]);
  return found.length === 1 ? found[0] : null;
}
const defaultReadText = (f) => fs.readFileSync(f, "utf8");
function probeIdentity(tool, command, key, statFile = defaultStat, readText = defaultReadText) {
  if (typeof command !== "string" || !path.isAbsolute(command)) return null;
  let st; try { st = statFile(command); } catch { return null; }
  if (!st?.isFile?.()) return null;
  if (/\.(cmd|bat)$/i.test(command)) {
    let text; try { text = readText(command); } catch { return null; }
    const target = shimTarget(text); if (!target) return null;
    let ts; try { ts = statFile(target); } catch { return null; }
    if (!ts?.isFile?.()) return null;
    const bytesOf = (f) => { try { return sha256(readText(f)); } catch { return null; } };
    const runtimeManifest = bytesOf(path.join(path.dirname(target), "runtime-manifest.json"));
    const hostConfig = bytesOf(path.join(path.dirname(path.dirname(command)), "config.json"));
    return sha256(canonicalJson({ schema: PROBE_RECORD, tool, command, shim: sha256(text), target, size: ts.size, mtimeMs: Math.trunc(ts.mtimeMs), runtimeManifest, hostConfig, key }));
  }
  return sha256(canonicalJson({ schema: PROBE_RECORD, tool, command, size: st.size, mtimeMs: Math.trunc(st.mtimeMs), key }));
}
export function batchKeyParts(args) {
  const at = args.indexOf("-p");
  const crate = at >= 0 ? args[at + 1] : null;
  const rest = at >= 0 ? [...args.slice(0, at), ...args.slice(at + 2)] : [];
  const ti = rest.indexOf("--target");
  const target = ti >= 0 && typeof rest[ti + 1] === "string" ? rest[ti + 1] : null;
  const keyRest = target ? [...rest.slice(0, ti), ...rest.slice(ti + 2)] : rest;
  const atKey = target && ti < at ? at - 2 : at;
  return { at, crate, rest, target, keyRest, atKey };
}
export function storedProbe(cache, tool, command, key, statFile, readText) {
  if (!cache) return null; const id = probeIdentity(tool, command, key, statFile, readText); if (!id) return null;
  const row = cache.read(id)?.row;
  return row?.schema === PROBE_RECORD && row.tool === tool && row.command === command && row.outcome?.ok === true ? row.outcome : null;
}
export function storeProbe(cache, tool, command, key, outcome, statFile, readText) {
  if (!cache || !outcome?.ok) return; const id = probeIdentity(tool, command, key, statFile, readText); if (!id) return;
  cache.write(id, { schema: PROBE_RECORD, tool, command, outcome });
}

let neutralDir = null;
function probeDir() {
  if (!neutralDir || !fs.existsSync(neutralDir)) neutralDir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-probe-"));
  return neutralDir;
}

export function stripJsonComments(text) {
  let out = ""; let i = 0; let inString = false;
  while (i < text.length) {
    const c = text[i];
    if (inString) { out += c; if (c === "\\") { out += text[i + 1] ?? ""; i += 2; continue; } if (c === "\"") inString = false; i++; continue; }
    if (c === "\"") { inString = true; out += c; i++; continue; }
    if (c === "/" && text[i + 1] === "/") { while (i < text.length && text[i] !== "\n") i++; continue; }
    if (c === "/" && text[i + 1] === "*") { i += 2; while (i < text.length && !(text[i] === "*" && text[i + 1] === "/")) i++; i += 2; continue; }
    out += c; i++;
  }
  return out.replace(/,(\s*[}\]])/g, "$1");
}

export function scanClassOf(id, scan = null) {
  const parts = String(id).split(":");
  const prefix = parts[0];
  if (prefix === "test") {
    const kind = TEST_SCAN_CLASS[`test:${parts[1]}`] ?? null;
    if (kind === "A" && scan?.brokerCall) return SCAN_CLASS.B;
    return kind === null ? null : SCAN_CLASS[kind];
  }
  if (CLASS_A_SCAN_PREFIXES.includes(prefix)) return SCAN_CLASS.A;
  if (CLASS_B_SCAN_PREFIXES.includes(prefix)) return SCAN_CLASS.B;
  return null;
}

const sha256 = (value) => crypto.createHash("sha256").update(value).digest("hex");

export { canonicalJson, digestScanSet, requiredScanIds, allFeaturesCheckIsRedundant };

const BUILD_ENV_NAMES = new Set(["CI", "GITHUB_ACTIONS", "CC", "CXX", "AR", "LD", "RANLIB", "RUSTC", "RUSTDOC", "RUSTFLAGS", "RUSTDOCFLAGS", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER",
  "RUSTUP_HOME", "RUSTUP_TOOLCHAIN", "CARGO_HOME", "CARGO", "TARGET", "HOST", "NODE_OPTIONS", "NODE_ENV", "SOURCE_DATE_EPOCH", "MACOSX_DEPLOYMENT_TARGET", "SDKROOT", "DEVELOPER_DIR",
  "VCINSTALLDIR", "LIB", "INCLUDE", "LIBPATH", "CFLAGS", "CXXFLAGS", "LDFLAGS", "CPPFLAGS", "OPENSSL_DIR", "OPENSSL_LIB_DIR", "OPENSSL_INCLUDE_DIR",
  "LIBCLANG_PATH", "LLVM_CONFIG_PATH", "ORT_LIB_LOCATION", "ORT_STRATEGY", "PROTOC", "WEBVIEW2_", "TAURI_"]);
const BUILD_ENV_PREFIXES = ["CARGO_", "RUSTC_", "RUSTUP_", "SCCACHE_", "RK_", "RIGHTKIT_", "PNPM_", "NPM_CONFIG_", "CMAKE_", "CFLAGS_", "CXXFLAGS_", "OPENSSL_", "ORT_", "ONNX", "TAURI_", "WEBVIEW2_", "WINDOWS_SDK", "MSVC"];
const BUILD_ENV_EXCLUDED = /^(RK_GATE_|RUSTRIGHT_|RIGHTKIT_BUILD_OWNERSHIP$|RIGHTKIT_CARRIED_CARGO_MAP$|RK_DIRECT_RECEIPT$|RIGHTKIT_CROSS_CC_DIR$|.*PROXY)/;
const normalizeRunTemp = (value) => String(value).replace(/rk-gate-shim-[A-Za-z0-9]+/g, "rk-gate-shim-*").replace(/rk-cargo-shim-[0-9a-f]+/g, "rk-cargo-shim-*");
export const buildEnvName = (name) => {
  const upper = String(name).toUpperCase();
  if (BUILD_ENV_EXCLUDED.test(upper)) return false;
  return BUILD_ENV_NAMES.has(upper) || BUILD_ENV_PREFIXES.some((prefix) => upper.startsWith(prefix));
};
const CARGO_ENV_NAMES = new Set([...BUILD_ENV_NAMES].filter((n) => !/^(NODE_OPTIONS|NODE_ENV)$/.test(n)));
const CARGO_ENV_PREFIXES = ["CARGO_", "RUSTC_", "RUSTUP_", "SCCACHE_", "CMAKE_", "CFLAGS_", "CXXFLAGS_", "OPENSSL_", "ORT_", "ONNX", "TAURI_", "WEBVIEW2_", "WINDOWS_SDK", "MSVC"];
const NODE_ENV_NAMES = new Set(["CI", "GITHUB_ACTIONS", "NODE_OPTIONS", "NODE_ENV", "SOURCE_DATE_EPOCH"]);
const NODE_ENV_PREFIXES = ["NPM_CONFIG_", "PNPM_"];
const NODE_ENV_LOCATIONS = /^(PNPM_HOME|NPM_CONFIG_CACHE|NPM_CONFIG_STORE_DIR|NPM_CONFIG_PREFIX|NPM_CONFIG_USERCONFIG|NPM_CONFIG_GLOBALCONFIG)$/;
const CARGO_TOOLS = new Set(["rustright", "cargo", "rustc", "rustfmt", "clippy", "rustdoc", "cargo-deny", "cargo-audit", "swift"]);
const NODE_TOOLS = new Set(["node", "pnpm", "npm", "npx", "tsc", "vitest", "biome", "oxlint", "eslint"]);
export const buildEnvNameFor = (tool) => (name) => {
  if (tool === null || tool === undefined) return buildEnvName(name);
  const upper = String(name).toUpperCase();
  if (BUILD_ENV_EXCLUDED.test(upper)) return false;
  const cargo = CARGO_ENV_NAMES.has(upper) || CARGO_ENV_PREFIXES.some((p) => upper.startsWith(p));
  if (CARGO_TOOLS.has(tool)) return cargo;
  if (NODE_TOOLS.has(tool)) return !NODE_ENV_LOCATIONS.test(upper) && (cargo || NODE_ENV_NAMES.has(upper) || NODE_ENV_PREFIXES.some((p) => upper.startsWith(p)));
  return upper === "CI" || upper === "GITHUB_ACTIONS";
};

export function inheritedEnvShape(env = {}, tool = null) {
  const relevant = buildEnvNameFor(tool);
  return Object.fromEntries(Object.entries(env).filter(([name, value]) => value !== undefined && value !== null && relevant(name)).map(([name, value]) => [String(name).toUpperCase(), sha256(normalizeRunTemp(value)).slice(0, 16)]).sort((x, y) => (x[0] < y[0] ? -1 : 1)));
}

export function inheritedEnvDigest(env = {}, tool = null) {
  const relevant = buildEnvNameFor(tool);
  const rows = Object.entries(env).filter(([name, value]) => value !== undefined && value !== null && relevant(name)).map(([name, value]) => [String(name).toUpperCase(), normalizeRunTemp(value)]);
  rows.sort((x, y) => (x[0] < y[0] ? -1 : x[0] > y[0] ? 1 : 0));
  return sha256(canonicalJson(rows));
}

export function scanCacheKey({ id, command, toolVersion, env = {}, inheritedEnv, digest }) {
  if (typeof inheritedEnv !== "string" || !/^[0-9a-f]{64}$/.test(inheritedEnv)) throw new TypeError("scanCacheKey: inheritedEnv must be the inheritedEnvDigest of the child environment");
  return sha256(canonicalJson({ id: String(id), command: String(command), toolVersion: String(toolVersion), env: { ...env }, inheritedEnv, digest: String(digest) }));
}

export function classACacheMismatch(expected, observed, fingerprint) {
  if (observed.actual === expected.expected && (!expected.status || observed.status === expected.status)
    && (expected.expected !== "hit" || !expected.key || expected.key === observed.key)) return null;
  return {
    id: fingerprint.id, expected: expected.expected, actual: observed.actual,
    reason: expected.unexpectedDrift ? `${expected.reason ?? "source inputs unchanged; unexpected non-input key drift"}: ${JSON.stringify(expected.unexpectedDrift)}` : (observed.reason ?? "validated lookup differs from forecast"),
    key: fingerprint.key, failureKey: fingerprint.failureKey,
    ...(expected.unexpectedDrift ? { unexpectedDrift: expected.unexpectedDrift, forecastReason: expected.reason } : {}),
    ...(expected.key ? { expectedKey: expected.key } : {}),
    ...(observed.key ? { actualKey: observed.key } : {}),
    ...(expected.status ? { expectedStatus: expected.status } : {}),
    ...(observed.status ? { actualStatus: observed.status } : {}),
  };
}

const CACHE_KEY_SHAPE = /^[0-9a-f]{64}$/;

export function fileScanCache(dir, { now = () => new Date(), fsApi = fs } = {}) {
  const file = (key) => (CACHE_KEY_SHAPE.test(key) ? path.join(dir, `${key}.json`) : null);
  const readOutcome = (key) => {
    const f = file(key);
    if (!f) return { entry: null, issue: "invalid cache key" };
    let source;
    try { source = fsApi.readFileSync(f, "utf8"); }
    catch (error) { return { entry: null, issue: error.code === "ENOENT" ? "expected entry absent; removal cause unknown" : "cache entry unreadable" }; }
    try {
      const { checksum, ...entry } = JSON.parse(source);
      if (checksum !== undefined && checksum !== sha256(JSON.stringify(entry))) return { entry: null, issue: "cache entry checksum failed" };
      return { entry, issue: null };
    } catch { return { entry: null, issue: "cache entry is malformed" }; }
  };
  return {
    read(key) { return readOutcome(key).entry; },
    readOutcome,
    write(key, row) {
      try {
        const f = file(key); if (!f) return;
        fsApi.mkdirSync(dir, { recursive: true });
        const tmp = `${f}.${process.pid}.${crypto.randomBytes(4).toString("hex")}.tmp`;
        const entry = { key, at: now().toISOString(), row };
        fsApi.writeFileSync(tmp, JSON.stringify({ ...entry, checksum: sha256(JSON.stringify(entry)) }));
        fsApi.renameSync(tmp, f);
      } catch {  }
    },
  };
}

const packageFlags = (units) => [].concat(units).flatMap((unit) => ["-p", unit]);

export function clippyArgs(units, { features = [], messageFormat, noDeps = true, locked = false, target = null } = {}) {
  return ["clippy", ...packageFlags(units), ...(messageFormat ? [`--message-format=${messageFormat}`] : []), ...(noDeps ? ["--no-deps"] : []), "--all-targets", ...(target ? ["--target", target] : []), ...features, ...(locked ? ["--locked"] : []), "--", "-D", "warnings"];
}

export function checkArgs(unit, { features = [], messageFormat, locked = false } = {}) {
  return ["check", "-p", unit, ...(messageFormat ? [`--message-format=${messageFormat}`] : []), "--all-targets", ...features, ...(locked ? ["--locked"] : [])];
}

const KEEP_GOING_SUBCOMMANDS = new Set(["build", "check", "clippy", "doc"]);
const NO_FAIL_FAST_SUBCOMMANDS = new Set(["test", "bench"]);
export function everyFailure(args) {
  const [sub, ...rest] = args;
  const until = rest.indexOf("--"); const own = until === -1 ? rest : rest.slice(0, until);
  const flag = KEEP_GOING_SUBCOMMANDS.has(sub) ? "--keep-going" : NO_FAIL_FAST_SUBCOMMANDS.has(sub) ? "--no-fail-fast" : null;
  return flag && !own.includes(flag) ? [sub, flag, ...rest] : args;
}
export function docArgs(unit) { return ["doc", "-p", unit, "--no-deps", "--all-features", "--locked"]; }
export const DOC_RUSTDOCFLAGS = "-D warnings";
export const DOC_RUSTDOC_ARGS = Object.freeze(["-D", "warnings"]);

export function fmtCheckArgs(unit = null) { return unit ? ["fmt", "-p", unit, "--check"] : ["fmt", "--all", "--check"]; }

export function metadataArgs({ noDeps = true } = {}) { return ["metadata", ...(noDeps ? ["--no-deps"] : []), "--format-version", "1", "--locked"]; }

const COMPILE_ENV = ["CC", "CXX", "AR", "LD", "RUSTC", "RUSTFLAGS", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "CARGO_TARGET_DIR", "CARGO_BUILD_TARGET", "MACOSX_DEPLOYMENT_TARGET", "CARGO_ENCODED_RUSTFLAGS"];
export function compileProofKey(scan, as = "check") {
  if (!scan || !Array.isArray(scan.args)) return null;
  const argv = scan.args[0] === "cargo" ? scan.args.slice(1) : scan.args;
  const sub = argv[0];
  if (sub !== "check" && sub !== "clippy") return null;
  if (as === "clippy" && sub !== "clippy") return null;
  const sep = argv.indexOf("--");
  const lints = as === "clippy" ? (sep < 0 ? [] : argv.slice(sep + 1)) : null;
  const packages = []; const features = []; let noDefault = false; let allFeatures = false; let target = null; let allTargets = false;
  for (let i = 1; i < argv.length; i += 1) {
    const a = argv[i];
    if (a === "--") break;
    if (a === "-p" || a === "--package") packages.push(argv[++i]);
    else if (a === "--features" || a === "-F") features.push(...String(argv[++i] ?? "").split(/[ ,]+/).filter(Boolean));
    else if (a.startsWith("--features=")) features.push(...a.slice(11).split(/[ ,]+/).filter(Boolean));
    else if (a === "--no-default-features") noDefault = true;
    else if (a === "--all-features") allFeatures = true;
    else if (a === "--target") target = argv[++i];
    else if (a === "--all-targets") allTargets = true;
    else if (a === "--locked" || a === "--keep-going" || a === "--no-deps" || a.startsWith("--message-format") || a === "--profile" || a.startsWith("--profile=") || a === "-j" || a === "--jobs" || a.startsWith("-j") || a.startsWith("--jobs=")) { if (a === "--profile" || a === "-j" || a === "--jobs") i += 1; }
    else return null;
  }
  if (packages.length !== 1 || !packages[0]) return null;
  const env = Object.fromEntries(COMPILE_ENV.map((k) => [k, scan.env?.[k] ?? null]));
  return JSON.stringify({ as, ...(lints ? { lints } : {}), cwd: scan.cwd ?? ".", package: packages[0], features: [...new Set(features)].sort(), noDefault, allFeatures, target, allTargets, env });
}

export function publisherRequirementScan(requirement, { platform = process.platform, nativeArch = process.arch, cargoCommand = ["cargo"], cargoLiveRoot = null, targetDirs = null, quiet = false, allowIgnored = false, batch = false } = {}) {
  const { id, workspace, cwd, executable, argv, env, phase, coverageKey } = requirement ?? {};
  if (typeof id !== "string" || !id || typeof coverageKey !== "string" || !coverageKey || !Array.isArray(argv) || !argv.every((arg) => typeof arg === "string") || !env || typeof env !== "object" || Array.isArray(env) || !["compile", "test"].includes(phase)) throw new TypeError("invalid publisher requirement");
  const plainDir = (value) => typeof value === "string" && /^(?:\.|[A-Za-z0-9_@+.-]+(?:\/[A-Za-z0-9_@+.-]+)*)$/.test(value) && !value.split("/").includes("..");
  if (!plainDir(workspace) || !plainDir(cwd) || !["cargo", "pnpm"].includes(executable) || !Array.isArray(cargoCommand) || !cargoCommand.length || !cargoCommand.every((part) => typeof part === "string" && part)) throw new TypeError("invalid publisher requirement command or workspace");
  const isRustTest = executable === "cargo" && phase === "test" && argv[0] === "test";
  let args = [...argv]; let runOutside;
  if (isRustTest && cargoLiveRoot) {
    const separator = args.indexOf("--");
    const runArgs = separator < 0 ? [] : args.slice(separator + 1);
    args = (separator < 0 ? args : args.slice(0, separator)).filter((arg) => arg !== "--no-fail-fast" && !arg.startsWith("--message-format="));
    args.push("--message-format=json");
    runOutside = { args: runArgs };
  }
  if (executable === "cargo") {
    args = oneOutput(isRustTest && cargoLiveRoot ? args : everyFailure(args), { platform, arch: nativeArch });
  }
  const scan = { id, coverageKey, ...(executable === "cargo" ? { executionWorkspace: workspace } : {}), publisherPhase: phase, class: SCAN_CLASS.B, root: executable === "cargo" && cargoLiveRoot ? "cargoLive" : "live", cwd, tool: executable === "cargo" ? cargoCommand[0] : executable, args: executable === "cargo" ? [...cargoCommand.slice(1), ...args] : args, env: { ...env, ...(targetDirs?.[workspace] ? { CARGO_TARGET_DIR: targetDirs[workspace] } : {}) }, ...(quiet && phase === "test" ? { quiet: true } : {}), ...(runOutside ? { runOutside } : {}), ...(isRustTest ? { publisherRustTest: true, allowIgnored } : {}), ...(executable === "pnpm" && phase === "test" ? { kind: "test" } : {}) };
  scan.command = commandText({ ...scan, env: {} });
  if (batch && executable === "cargo") {
    const offset = scan.args[0] === "cargo" ? 1 : 0;
    const sub = scan.args[offset];
    const at = scan.args.indexOf("-p");
    const crate = at >= 0 ? scan.args[at + 1] : null;
    const eligible = phase === "compile" ? ["check", "clippy", "doc"].includes(sub) : isRustTest && Boolean(runOutside);
    if (eligible && at > offset && typeof crate === "string" && !crate.startsWith("-") && scan.args.indexOf("-p", at + 1) < 0) {
      const rest = [...scan.args.slice(0, at), ...scan.args.slice(at + 2)];
      if (!rest.some((w) => /^(?:--features(?:=.*)?|-F.*)$/.test(w))) {
        const key = sha256(canonicalJson({ publisher: true, phase, tool: scan.tool, workspace: scan.executionWorkspace ?? null, cwd: scan.cwd, root: scan.root, env: scan.env, rest, at, allowIgnored: scan.allowIgnored === true, quiet: scan.quiet === true })).slice(0, 16);
        const ti = rest.indexOf("--target"); const target = ti >= 0 && typeof rest[ti + 1] === "string" ? rest[ti + 1] : null;
        scan.batchable = { key, at, crate, unit: crate, ...(target ? { target } : {}) };
      }
    }
  }
  return scan;
}

export function assertCanonicalRequirements(entries) {
  if (!Array.isArray(entries) || !entries.length) throw new Error("unit list needs compile requirements");
  const ids = new Set();
  for (const entry of entries) {
    if (typeof entry?.selector !== "string" || !Array.isArray(entry.requirements) || !entry.requirements.length) throw new Error("each unit needs a nonempty canonical compile plan");
    for (const r of entry.requirements) {
      const body = { workspace: r.workspace, cwd: r.cwd, executable: r.executable, ...(r.internal === undefined ? {} : { internal: r.internal }), argv: r.argv, env: r.env, phase: r.phase };
      if (typeof r.id !== "string" || ids.has(r.id) || typeof r.workspace !== "string" || !r.workspace || typeof r.cwd !== "string" || !r.cwd || (typeof r.executable !== "string" && !(r.executable === null && r.internal === "scanCrateForSecrets")) || !Array.isArray(r.argv) || !r.argv.every((x) => typeof x === "string") || !r.env || typeof r.env !== "object" || Array.isArray(r.env) || !["test", "compile", "check"].includes(r.phase) || sha256(JSON.stringify(body)) !== r.coverageKey) throw new Error(`invalid or duplicate canonical requirement ${r.id ?? "<missing>"}`);
      ids.add(r.id);
    }
  }
}

export function blockedUnitsOf({ dependencies = {}, initialFailures = new Set() } = {}) {
  const blocked = new Set(initialFailures);
  for (let changed = true; changed;) { changed = false; for (const [selector, deps] of Object.entries(dependencies)) if (!blocked.has(selector) && deps.some((dep) => blocked.has(dep))) { blocked.add(selector); changed = true; } }
  return blocked;
}

export function planUnitListScans({ entries, planned = [], normalizedCwds = new Map(), adapt, blocked = new Set() }) {
  assertCanonicalRequirements(entries);
  if (typeof adapt !== "function") throw new TypeError("planUnitListScans needs the publisher scan adapter");
  const proofs = new Map();
  for (const scan of planned) {
    if (scan?.class !== SCAN_CLASS.B || scan.deferred || scan.publisherPhase) continue;
    for (const as of ["check", "clippy"]) { const key = compileProofKey(scan, as); if (key !== null && !proofs.has(key)) proofs.set(key, scan.id); }
  }
  const scans = []; const scanOf = new Map(); const providerOf = new Map(); const provers = new Set(); const byCoverage = new Map();
  for (const entry of entries) for (const r of entry.requirements) {
    if (blocked.has(entry.selector)) continue;
    const seen = byCoverage.get(r.coverageKey);
    if (seen) { if (seen.scan) scanOf.set(r.id, seen.scan); else { providerOf.set(r.id, seen.provider); } continue; }
    const scan = adapt({ ...r, cwd: normalizedCwds.get(r.id) ?? r.cwd });
    const argv = scan.args[0] === "cargo" ? scan.args.slice(1) : scan.args;
    const key = r.executable === "cargo" && r.phase === "compile" ? compileProofKey(scan, argv[0] === "clippy" ? "clippy" : "check") : null;
    const provider = key === null ? undefined : proofs.get(key);
    if (provider) { providerOf.set(r.id, provider); provers.add(provider); byCoverage.set(r.coverageKey, { provider }); continue; }
    scans.push(scan); scanOf.set(r.id, scan.id); byCoverage.set(r.coverageKey, { scan: scan.id });
  }
  return { scans, scanOf, providerOf, provers: [...provers] };
}

export async function judgeUnitList({ entries, dependencies = {}, blocked = new Set(), scanOf, providerOf, rowOf, verify }) {
  const results = [];
  for (const entry of entries) for (const r of entry.requirements) {
    const member = { selector: entry.selector, id: r.id, coverageKey: r.coverageKey };
    if (blocked.has(entry.selector)) { results.push({ ...member, status: "blocked" }); continue; }
    const providerId = scanOf.has(r.id) ? null : providerOf.get(r.id) ?? null;
    const row = rowOf(scanOf.get(r.id) ?? providerId);
    Object.assign(member, providerId ? { providedBy: providerId } : scanOf.has(r.id) ? { scan: scanOf.get(r.id) } : {});
    let status = "failed"; let evidenceHash;
    try {
      const attempts = row ? [{ id: row.id, status: row.status, ...(row.code ? { code: row.code } : {}), command: row.command, ...(providerId ? { provedBy: providerId } : {}), ...(row.snapshotEvidence ? { snapshotEvidence: row.snapshotEvidence } : {}) }] : [];
      const checked = await verify({ row, member, attempts, requirement: r });
      if (row?.status === "pass" && checked?.ok === true && typeof checked.evidenceHash === "string" && /^[0-9a-f]{64}$/.test(checked.evidenceHash)) { status = "passed"; evidenceHash = checked.evidenceHash; }
    } catch {  }
    results.push({ ...member, status, ...(evidenceHash ? { evidenceHash } : {}) });
  }
  const own = new Set(results.filter((r) => r.status === "failed").map((r) => r.selector));
  const bad = new Set(results.filter((r) => r.status !== "passed").map((r) => r.selector));
  const present = new Set(entries.map((e) => e.selector));
  for (let changed = true; changed;) { changed = false; for (const [selector, deps] of Object.entries(dependencies)) if (!bad.has(selector) && present.has(selector) && deps.some((dep) => bad.has(dep))) { bad.add(selector); changed = true; } }
  for (const r of results) if (bad.has(r.selector) && !own.has(r.selector) && r.status === "passed") { r.status = "blocked"; delete r.evidenceHash; }
  return results;
}

export function sameCommand(stored, s) { return keyCommand({ command: stored, runOutside: s.runOutside }) === keyCommand(s); }
export function usableStoredPass(hit, s, { cacheKey, viaSeam = false } = {}) {
  const row = hit?.row;
  if (!hit || hit.key !== cacheKey || row?.status !== "pass" || row.id !== s.id || !sameCommand(row.command, s)) return false;
  if (row.batchedWith || row.batchCommand) return false;
  if ((s.kind === "test" || s.runOutside) && testResultsProblem(row.results) !== null) return false;
  if ((s.coverageKey || s.provesPublisher) && viaSeam && !/^[0-9a-f]{64}$/.test(row.snapshotEvidence?.receiptSha256 ?? "")) return false;
  if (s.e2e === true && !s.runOutside && !Array.isArray(row.executableProof?.binaries)) return false;
  if (Array.isArray(s.testGroup)) {
    if (!row.memberRuns || typeof row.memberRuns !== "object") return false;
    for (const m of s.testGroup) { const v = row.memberRuns[m.id]; if (!v || v.status !== "pass" || testResultsProblem(v.results) !== null || (s.e2e === true && !Array.isArray(v.executableProof?.binaries))) return false; }
  }
  return true;
}
export function storedPassRow(s, row) {
  const memberRuns = row.memberRuns ? Object.fromEntries(Object.entries(row.memberRuns).map(([id, v]) => { const { acceptedBinaries: _bins, ...rest } = v ?? {}; void _bins; return [id, rest]; })) : null;
  return { id: s.id, class: s.class, command: s.command, tool: s.tool ?? null, toolVersion: row.toolVersion, status: "pass", ...(row.executableProof ? { executableProof: row.executableProof } : {}), ...(row.snapshotEvidence || s.coverageKey || s.provesPublisher ? { snapshotEvidence: row.snapshotEvidence ?? null } : {}), ...(row.testRun || s.coverageKey ? { testRun: row.testRun ?? null } : {}), ...(row.results ? { results: row.results } : {}), ...(memberRuns ? { memberRuns } : {}) };
}
export function executableProofOf(accepted, boundDirs) {
  return { boundDirs: [...(boundDirs ?? [])].map(String), binaries: (accepted ?? []).map((b) => ({ executable: b.executable, package: b.package ?? null, target: b.target ?? null, version: b.version ?? null, manifestDir: b.manifestDir ?? null, sha256: b.sha256 })) };
}

export function provenExecutables(proof, { generationRoots = null, platform = process.platform, ops = TEST_RUN_OPS } = {}) {
  if (!proof || !Array.isArray(proof.binaries) || !Array.isArray(proof.boundDirs)) return { accepted: null, why: "no stored executable proof" };
  if (!proof.binaries.length) return { accepted: [] };
  if (proof.binaries.some((b) => typeof b?.executable !== "string" || !/^[0-9a-f]{64}$/.test(String(b?.sha256 ?? "")))) return { accepted: null, why: "the stored proof is malformed" };
  const contained = containTestExecutables(proof.binaries.map((b) => ({ ...b })), { boundDirs: proof.boundDirs, generationRoots, platform, ops });
  if (contained.problems.length) return { accepted: null, why: contained.problems.slice(0, 3).join("; ") };
  if (contained.accepted.length !== proof.binaries.length) return { accepted: null, why: "not every stored executable is still there" };
  for (let i = 0; i < proof.binaries.length; i += 1) if (contained.accepted[i].sha256 !== proof.binaries[i].sha256) return { accepted: null, why: `${proof.binaries[i].executable} changed since its plain row passed` };
  return { accepted: contained.accepted };
}

export function keyCommand(s) {
  const base = String(s.command ?? "").replace(/(^|\s)--jobs\s+\d+(?=\s|$)/g, "");
  return s.runOutside ? `${base} ;; run ${canonicalJson(s.runOutside)}` : base;
}

export function singleFlightProbe(probe) {
  const pending = new Map(); const completed = new Map();
  return async (key, ...args) => {
    if (completed.has(key)) return completed.get(key);
    if (pending.has(key)) return pending.get(key);
    const job = Promise.resolve().then(() => probe(...args));
    pending.set(key, job);
    try { const outcome = await job; if (!outcome?.transient) completed.set(key, outcome); return outcome; }
    finally { pending.delete(key); }
  };
}

export { CLIPPY_UNIVERSAL_FEATURE_FLAGS, clippyBatchPlan, clippySelectionOf };

export function sidecarBoundCrate({ dir, exists = fs.existsSync, readFile = (f) => fs.readFileSync(f, "utf8") }) {
  for (const base of [dir, path.join(dir, "src-tauri")]) {
    for (const name of ["tauri.conf.json", "tauri.conf.json5", "Tauri.toml"]) {
      const file = path.join(base, name);
      let body;
      try { if (!exists(file)) continue; body = readFile(file); } catch { continue; }
      try {
        const conf = JSON.parse(body);
        const list = conf?.bundle?.externalBin ?? conf?.tauri?.bundle?.externalBin;
        if (Array.isArray(list) && list.length) return { bound: true, file, externalBin: list };
        const dist = conf?.bundle?.frontendDist ?? conf?.frontendDist ?? conf?.tauri?.bundle?.frontendDist ?? conf?.build?.frontendDist;
        if (typeof dist === "string" && dist.length) return { bound: true, file, externalBin: null, frontendDist: dist };
        if (Array.isArray(dist) && dist.length) return { bound: true, file, externalBin: null, frontendDist: dist };
        continue;
      } catch {  }
      if (/(^|[\s{,"'])externalBin["']?\s*[:=]\s*\[\s*["']/.test(body)) return { bound: true, file, externalBin: null };
      if (/(^|[\s{,"'])frontendDist["']?\s*[:=]\s*(\[\s*)?["']/.test(body)) return { bound: true, file, externalBin: null, frontendDist: null };
    }
  }
  return { bound: false };
}

const posix = (p) => p.replaceAll("\\", "/");
const SAFE_UNIT_NAME = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;
const ABSOLUTE_PATH = /^(?:[A-Za-z]:|[\\/])/;
function containedPath(raw, contentRoot) {
  const text = String(raw);
  if (text === "" || text.includes("\0")) return { refused: "empty or contains a NUL" };
  const unified = posix(text);
  if (ABSOLUTE_PATH.test(unified) || path.isAbsolute(text) || path.win32.isAbsolute(text)) return { refused: "absolute path" };
  const norm = path.posix.normalize(unified);
  if (norm === ".." || norm.startsWith("../")) return { refused: "escapes the content root" };
  const rel = path.relative(path.resolve(contentRoot), path.resolve(contentRoot, norm));
  if (rel === ".." || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)) return { refused: "escapes the content root" };
  return { path: norm };
}
const PNPM_NO_HOOKS_ENV = Object.freeze({ npm_config_ignore_pnpmfile: "true", npm_config_ignore_scripts: "true", pnpm_config_ignore_pnpmfile: "true", pnpm_config_ignore_scripts: "true" });
const PNPM_RUN_ENV = Object.freeze({ pnpm_config_verify_deps_before_run: "false" });

export const TSC_PROJECT = "{tscProject}";
const DIST_TYPES = /^\.\/dist\/(.+)\.d\.ts$/;
export function writeTscProject({ contentRoot, packageDir, workspace, tmpdir = os.tmpdir() }) {
  const paths = {};
  for (const rel of workspace) {
    const dir = path.join(contentRoot, rel);
    let manifest;
    try { manifest = JSON.parse(fs.readFileSync(path.join(dir, "package.json"), "utf8").replace(/^﻿/, "")); }
    catch (e) { throw new Error(`${rel}/package.json: ${e.message}`); }
    if (typeof manifest.name !== "string" || path.resolve(dir) === path.resolve(packageDir)) continue;
    const exported = manifest.exports && typeof manifest.exports === "object" ? Object.entries(manifest.exports) : [];
    for (const [sub, target] of exported) {
      const types = target && typeof target === "object" ? (target.types ?? target.development?.types ?? target.default?.types ?? null) : null;
      const m = typeof types === "string" ? DIST_TYPES.exec(types) : null;
      if (!m) continue;
      if (sub.includes("*")) {
        if (!sub.endsWith("*") || (sub.match(/\*/g) ?? []).length !== 1 || (m[1].match(/\*/g) ?? []).length !== 1) throw new Error(`${manifest.name} exports ${sub} with types ${types}: only one trailing * pattern maps to src`);
        if (!fs.existsSync(path.join(dir, "src"))) throw new Error(`${manifest.name} exports ${sub} with types ${types}, and ${rel}/src does not exist`);
        paths[`${manifest.name}${sub.slice(1)}`] = [`src/${m[1]}.ts`, `src/${m[1]}.tsx`, `src/${m[1]}/index.ts`, `src/${m[1]}/index.tsx`].map((f) => path.join(dir, f));
        continue;
      }
      const source = [`src/${m[1]}.ts`, `src/${m[1]}.tsx`, `src/${m[1]}/index.ts`, `src/${m[1]}/index.tsx`].map((f) => path.join(dir, f)).find((f) => fs.existsSync(f));
      if (!source) throw new Error(`${manifest.name} exports ${sub} with types ${types}, and ${rel}/src has no committed source for it`);
      paths[sub === "." ? manifest.name : `${manifest.name}${sub.slice(1)}`] = [source];
    }
  }
  const typeRoots = [];
  for (let d = path.resolve(packageDir); ; d = path.dirname(d)) {
    const at = path.join(d, "node_modules", "@types");
    if (fs.existsSync(at)) typeRoots.push(at);
    if (path.dirname(d) === d) break;
  }
  // Windows TEMP can contain a short name such as RUNNER~1. Pass the
  // physical path to pnpm without relaxing the shell shim argument policy.
  const out = fs.mkdtempSync(path.join(fs.realpathSync.native(tmpdir), "rk-tsc-"));
  const file = path.join(out, "tsconfig.json");
  fs.writeFileSync(file, `${JSON.stringify({ extends: path.join(packageDir, "tsconfig.json"), compilerOptions: { noEmit: true, rootDir: path.resolve(contentRoot), typeRoots, paths } }, null, 2)}\n`);
  return { dir: out, file };
}
const CONFIG_CRATE_FILE = /(^|\/)Cargo\.(toml|lock)$/;
const JS_TOOLING_FILE = /(^|\/)(package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml)$/;
export const WORKSPACE_RUST_FILE = /^(Cargo\.(toml|lock)|rust-toolchain(\.toml)?|\.?clippy\.toml|\.?rustfmt\.toml|\.cargo\/(?!audit\.toml$).+|vendor\/.+)$/;
export const ANCESTOR_RUST_CONFIG_FILE = /^(rust-toolchain(\.toml)?|\.?clippy\.toml|\.?rustfmt\.toml|\.cargo\/(?!audit\.toml$).+)$/;
export const ANCESTOR_DENY_FILE = /^(deny\.toml|\.cargo\/audit\.toml)$/;
export const ancestorDirsOf = (ws) => {
  const parts = ws === "." ? [] : String(ws).split("/").filter(Boolean);
  return [".", ...parts.map((_, i) => parts.slice(0, i + 1).join("/"))];
};
export const ancestorConfigChanged = (ws, changed, pattern = ANCESTOR_RUST_CONFIG_FILE) => ancestorDirsOf(ws).some((dir) => changed.some((f) => {
  const rel = dir === "." ? f : f.startsWith(`${dir}/`) ? f.slice(dir.length + 1) : null;
  return rel !== null && pattern.test(rel);
}));
export const SHARED_RUST_SCOPE_FILE = /^(ci\/rk-pipeline\.json|packages\/release\/(bin\/rightkit-gate|deterministic-scans|scan-digest|advisory-exceptions|crate-workspaces|lock-graph|cargo-target-shim)\.mjs)$/;
const WORKSPACE_JS_FILE = /^(package\.json|pnpm-lock\.yaml|pnpm-workspace\.yaml|\.npmrc)$/;
export const ESLINT_CONFIG_FILES = Object.freeze([
  "eslint.config.js", "eslint.config.mjs", ".eslintrc.json",
  "eslint.config.cjs", "eslint.config.ts", "eslint.config.mts", "eslint.config.cts",
  ".eslintrc", ".eslintrc.js", ".eslintrc.cjs", ".eslintrc.yaml", ".eslintrc.yml",
]);
export const BIOME_CONFIG_FILES = Object.freeze(["biome.json", "biome.jsonc"]);
export const OXLINT_CONFIG_FILES = Object.freeze([".oxlintrc.json", "oxlint.config.ts", "oxlint.config.mts", "oxlint.config.cts", "oxlint.config.js", "oxlint.config.mjs", "oxlint.config.cjs"]);
const SUITE_API_INPUT = /^(contracts\/right-suite-api\.v1\.json|scripts\/gen-suite-api\.mjs|crates\/rightkit-license\/src\/suite_api_generated\.rs|packages\/app-update\/src\/suite-api\.generated\.ts|packages\/release\/suite-api\.generated\.mjs|swift\/RightKitSwift\/Sources\/RightKitLicense\/RightSuiteAPI\.generated\.swift)$/;
const GENERATOR_INPUT = /^(crates\/[^/]+\/(Cargo\.toml|README\.md)|packages\/[^/]+\/(package\.json|README\.md)|Cargo\.toml|packages\/release\/(rightkit-versions\.json|rightkit-ownership\.json|ownership-availability\.mjs)|scripts\/generate-(index|port-matrix)\.mjs|INDEX\.md|docs\/(ADOPTION|CAPABILITY-MAP|PORT-MATRIX)\.md|docs\/port-matrix\.(html|json))$/;
const PROBES = Object.freeze({
  rustfmt: ["--version"], node: ["--version"], rustright: ["cargo", "--version"], pnpm: ["--version"],
  actionlint: ["-version"], shellcheck: ["--version"], oxlint: ["--version"], "right-git": ["--version"], swift: ["--version"],
  "cargo-deny": ["--version"], "cargo-audit": ["audit", "--version"],
});
export const PINNED_SCAN_TOOLS = Object.freeze({ shellcheck: "0.11.0", oxlint: "1.89.0" });
export const LIVE_SCAN_IDS = Object.freeze(["pnpm-audit", "ghsa-audit"]);
export const CACHEABLE_INTERNAL = new Set(["ghsa-audit", "advisory-exceptions", "feature-coverage", "secret-scan", "json-parse", "toml-parse", "yaml-parse", "license", "changelog-version", "ownership-catalog", "swift-lock", "gradle-lock", "python-lock"]);
export const FAILURE_UNCACHEABLE_INTERNAL = new Set(["ghsa-audit", "advisory-exceptions"]);
const PLAN_DIGEST_MEMO = new Map();
export const FAILURE_KEY_SCHEMA = "deterministic-failure/4";
export const INTERNAL_RULES_SCHEMA = "rightkit.internal-rules/1";
export function flatKeyInputs(text) { const out = new Map(); const walk = (v, at) => { if (v && typeof v === "object") { if (Array.isArray(v) && v.length === 2 && typeof v[0] === "string" && typeof v[1] !== "object") { out.set(`${String(at).replace(/\.\d+$/, "")}/${v[0]}`, String(v[1])); return; } for (const [k, x] of Object.entries(v)) walk(x, at ? `${at}.${k}` : k); } else out.set(at, String(v)); }; const s = String(text); const m = /^([\[{][\s\S]*[\]}]):([^\]}]+)$/.exec(s); try { walk(JSON.parse(m ? m[1] : s), ""); if (m) out.set("(key suffix)", m[2]); } catch { out.set("inputs", s); } return out; }
const isBlobId = (v) => typeof v === "string" && /^[0-9a-f]{40}([0-9a-f]{24})?$/.test(v);
export function carryOverProof(before, after, { entryNow }) {
  const no = (why) => ({ ok: false, why });
  if (!before || !after) return no("no stored key parts");
  if (before.toolVersion !== after.toolVersion) return no("tool changed");
  const relevant = (env) => Object.fromEntries(Object.entries(env ?? {}).filter(([k]) => buildEnvName(k)));
  if (canonicalJson(relevant(before.env)) !== canonicalJson(relevant(after.env))) return no("scan environment changed");
  if (before.inherited !== after.inherited) {
    if (!before.inheritedShape || !after.inheritedShape) return no("inherited environment changed (no shape to compare)");
    const names = [...new Set([...Object.keys(before.inheritedShape), ...Object.keys(after.inheritedShape)])].filter((k) => before.inheritedShape[k] !== after.inheritedShape[k]);
    const kept = names.filter((k) => buildEnvName(k));
    if (kept.length) return no(`inherited environment changed: ${kept.slice(0, 5).join(", ")}`);
  }
  const a = flatKeyInputs(before.inputs ?? ""); const b = flatKeyInputs(after.inputs ?? "");
  const changed = [...new Set([...a.keys(), ...b.keys()])].filter((k) => a.get(k) !== b.get(k));
  const carried = []; const edited = []; const file0 = (k) => k.slice(k.indexOf("/") + 1);
  for (const k of changed) {
    if (!a.has(k) || !b.has(k)) return no(`input entry ${k} added or removed`);
    if (k === "(key suffix)" || k === "inputs") return no(`${k} changed`);
    const was = a.get(k); const now = b.get(k);
    if (isBlobId(was) && isBlobId(now)) { edited.push(file0(k)); continue; }
    if (!isBlobId(was) || isBlobId(now)) return no(`${k}: not a content id becoming a derived value`);
    const file = k.slice(k.indexOf("/") + 1);
    let id = null; try { id = entryNow(file); } catch { id = null; }
    if (id !== was) return no(`${k}: the file changed since the stored pass`);
    carried.push(file);
  }
  return edited.length ? { ok: false, why: "own files edited", edited, carried } : { ok: true, carried };
}

export function explainKeyChange(before, after) {
  const flat = (text) => { const out = new Map(); const walk = (v, at) => { if (v && typeof v === "object") { if (Array.isArray(v) && v.length === 2 && typeof v[0] === "string" && typeof v[1] !== "object") { out.set(`${String(at).replace(/\.\d+$/, "")}/${v[0]}`, String(v[1])); return; } for (const [k, x] of Object.entries(v)) walk(x, at ? `${at}.${k}` : k); } else out.set(at, String(v)); }; const s = String(text); const m = /^([\[{][\s\S]*[\]}]):([^\]}]+)$/.exec(s); try { walk(JSON.parse(m ? m[1] : s), ""); if (m) out.set("(key suffix)", m[2]); } catch { out.set("inputs", s); } return out; };
  const a = flat(before?.inputs ?? ""); const b = flat(after?.inputs ?? "");
  const inputs = [...new Set([...a.keys(), ...b.keys()])].filter((k) => a.get(k) !== b.get(k)).sort();
  const envKeys = [...new Set([...Object.keys(before?.env ?? {}), ...Object.keys(after?.env ?? {})])].filter((k) => buildEnvName(k) && (before?.env ?? {})[k] !== (after?.env ?? {})[k]).sort();
  const blob = (v) => typeof v === "string" && /^[0-9a-f]{40}([0-9a-f]{24})?$/.test(v);
  const day = (k) => k === "day" && /^\d{4}-\d{2}-\d{2}$/.test(String(a.get(k))) && /^\d{4}-\d{2}-\d{2}$/.test(String(b.get(k)));
  const contentOnly = inputs.length > 0 && inputs.every((k) => day(k) || ((blob(a.get(k)) || !a.has(k)) && (blob(b.get(k)) || !b.has(k)) && (a.has(k) || b.has(k))));
  const commandChanged = before?.command !== undefined && after?.command !== undefined && before.command !== after.command;
  const toolChanged = before?.toolVersion !== after?.toolVersion;
  const inheritedChanged = before?.inherited !== after?.inherited;
  const changedParts = [
    ...(toolChanged ? ["toolVersion"] : []),
    ...(commandChanged ? ["command"] : []),
    ...(envKeys.length ? ["env"] : []),
    ...(inheritedChanged ? ["inheritedEnv"] : []),
    ...(inputs.length ? ["inputs"] : []),
  ];
  return {
    inputs: inputs.slice(0, 12), inputsChanged: inputs.length, contentOnly,
    changedParts,
    ...(commandChanged ? { command: { from: before.command, to: after.command } } : {}),
    ...(toolChanged ? { tool: { from: before?.toolVersion ?? null, to: after?.toolVersion ?? null } } : {}),
    ...(envKeys.length ? { env: envKeys.slice(0, 12) } : {}),
    ...(inheritedChanged ? { inheritedEnv: before?.inheritedShape && after?.inheritedShape ? [...new Set([...Object.keys(before.inheritedShape), ...Object.keys(after.inheritedShape)])].filter((k) => before.inheritedShape[k] !== after.inheritedShape[k]).sort().slice(0, 20) : true } : {}),
  };
}
export const isRustTestRowId = (id) => /^test:(?:rust(?:-serial)?|batch):/.test(String(id));
export const isTestCompileFailure = (text) => /could not compile `[^`]+`/.test(String(text ?? "")) && !/test result: FAILED|panicked at/.test(String(text ?? ""));
export const isFailureCacheableCompileId = (id) => /^(?:check|check-features|check-dependent|clippy|doc)(?::|$)/.test(String(id));
export function isDeterministicCompileDiagnostics(text) {
  const t = String(text ?? "");
  const diagnostics = /(?:^|\n)\s*error(?:\[[A-Za-z]\d+\])?: /.test(t) || /could not compile|aborting due to/.test(t);
  const environmental = /failed to (?:download|fetch|get|update|load source|create|write|open|remove)|network|spurious|timed out|No space left|Too many open files|Permission denied|Resource temporarily|Text file busy|internal compiler error|panicked at|proc[ -]?macro panicked|error: proc macro panicked|pkg-config|PKG_CONFIG|system library|was not found in the pkg-config search path|Package [^\n]* was not found|linker `[^`]*` not found|unable to find library|cannot find -l|signal: |SIGKILL|SIGSEGV|Killed|failed to select a version for|no matching package named|location searched:|candidate versions found which didn't match|couldn't read [^\n]*: No such file|failed to read [^\n]*(?:generated|OUT_DIR|include!)|No such file or directory \(os error 2\)[^\n]*(?:generated|OUT_DIR|\.rs['"]?$)|missing generated|generated file[^\n]*not found|The system cannot find the (?:file|path) specified|os error [23]\b/i.test(t);
  return diagnostics && !environmental;
}
export const isLiveScan = (id) => LIVE_SCAN_IDS.some((p) => id === p || String(id).startsWith(`${p}:`));
export const REGISTRY_SCAN_IDS = Object.freeze(["pnpm-lockfile"]);
export const isRegistryScan = (id) => REGISTRY_SCAN_IDS.some((p) => id === p || String(id).startsWith(`${p}:`));
export const RUSTFMT_BATCH = 120;
function pathBucketHash(text) {
  let h = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) { h ^= text.charCodeAt(i); h = Math.imul(h, 0x01000193) >>> 0; }
  return h;
}
export const RUSTFMT_BUCKET_BYTES = 24000;
export function rustfmtBuckets(files) {
  const sorted = [...files].sort();
  let count = 1;
  while (count * 100 < sorted.length) count *= 2;
  for (;;) {
    const buckets = Array.from({ length: count }, () => []);
    for (const f of sorted) buckets[pathBucketHash(f) % count].push(f);
    if (buckets.every((b) => b.reduce((n, f) => n + f.length + 3, 0) <= RUSTFMT_BUCKET_BYTES)) return buckets.filter((b) => b.length);
    count *= 2;
  }
}

export function inTreeGate(contentRoot, exists = fs.existsSync) {
  const here = path.dirname(fileURLToPath(import.meta.url));
  const real = (p) => { try { return fs.realpathSync(p); } catch { return path.resolve(p); } };
  const own = real(path.resolve(here, "..", ".."));
  return own === real(contentRoot) && exists(path.join(own, "scripts", "gen-suite-api.mjs"));
}
const PROBE_VERSION = Object.freeze({
  shellcheck: (text) => { const m = /^version:\s*(\S+)\s*$/m.exec(text); return m ? `shellcheck ${m[1]}` : null; },
  oxlint: (text) => { const m = /\b(\d+\.\d+\.\d+)\b/.exec(String(text).split(/\r?\n/).find((l) => l.trim()) ?? ""); return m ? `oxlint ${m[1]}` : null; },
});
export function pinnedVersionProblem(tool, version) {
  const required = PINNED_SCAN_TOOLS[tool];
  if (!required || version === `${tool} ${required}`) return null;
  return `${tool} found ${version ? `"${version}"` : "with no readable version"}, class A requires ${tool} ${required} (PINNED_SCAN_TOOLS in @rightkit/release deterministic-scans.mjs); another version judges scripts differently, so it is refused, never passed or skipped`;
}

export const TRUSTED_SCAN_TOOLS = Object.freeze(["actionlint", "shellcheck", "oxlint", "cargo-deny", "cargo-audit"]);
const SHA256_HEX = /^[0-9a-f]{64}$/i;

export function scanToolPolicyFromPipeline(tools, platform = process.platform) {
  const policy = {};
  for (const name of TRUSTED_SCAN_TOOLS) {
    const entry = tools && typeof tools === "object" && Object.hasOwn(tools, name) ? tools[name] : null;
    const host = entry && typeof entry === "object" && Object.hasOwn(entry, platform) ? entry[platform] : null;
    if (host && typeof host === "object") policy[name] = { path: host.path, sha256: host.sha256, version: host.version ?? entry.version };
  }
  return policy;
}

const sha256OfFile = (file) => {
  const hash = crypto.createHash("sha256"); const fd = fs.openSync(file, "r");
  try { const buffer = Buffer.alloc(1 << 20); for (let n = fs.readSync(fd, buffer, 0, buffer.length, null); n > 0; n = fs.readSync(fd, buffer, 0, buffer.length, null)) hash.update(buffer.subarray(0, n)); } finally { fs.closeSync(fd); }
  return hash.digest("hex");
};
const DEFAULT_TOOL_OPS = Object.freeze({ realpath: (p) => fs.realpathSync.native(p), stat: (p) => fs.statSync(p), digestFile: sha256OfFile });

export function resolveTrustedScanTool(tool, { policy, platform = process.platform, ops } = {}) {
  const o = { ...DEFAULT_TOOL_OPS, ...ops };
  const where = `ci/rk-pipeline.json tools.${tool}.${platform}`;
  const entry = policy && typeof policy === "object" && Object.hasOwn(policy, tool) ? policy[tool] : null;
  const untrusted = (why) => ({ ok: false, code: "TOOL_UNTRUSTED", why: `${why}; a binary found on PATH is never trusted and an unenrolled scan tool is never passed (the host's scan-tool policy owner enrols it: ${where} with an absolute path, the file's sha256 and its version, handed to the gate as options.toolPolicy)` });
  if (!entry || typeof entry !== "object") return untrusted(`${tool} is not enrolled in the scan-tool policy`);
  const paths = platform === "win32" ? path.win32 : path.posix;
  if (typeof entry.path !== "string" || !paths.isAbsolute(entry.path) || entry.path.split(/[\\/]/).includes("..") || entry.path.includes("\0")) return untrusted(`the ${tool} enrolment has no absolute path without '..'`);
  if (typeof entry.sha256 !== "string" || !SHA256_HEX.test(entry.sha256)) return untrusted(`the ${tool} enrolment has no sha256`);
  if (typeof entry.version !== "string" || !entry.version.trim()) return untrusted(`the ${tool} enrolment has no version`);
  let real; let meta;
  try { real = o.realpath(entry.path); meta = o.stat(real); } catch (e) { return { ok: false, code: "TOOL_MISSING", why: `the enrolled ${tool} ${entry.path} cannot be resolved (${e.code ?? e.message})` }; }
  if (!meta.isFile?.()) return { ok: false, code: "TOOL_MISSING", why: `the enrolled ${tool} ${real} is not a regular file` };
  if (platform !== "win32" && (meta.mode & 0o111) === 0) return { ok: false, code: "TOOL_MISSING", why: `the enrolled ${tool} ${real} is not executable` };
  let digest;
  try { digest = o.digestFile(real); } catch (e) { return { ok: false, code: "TOOL_MISSING", why: `the enrolled ${tool} ${real} cannot be read for its identity (${e.code ?? e.message})` }; }
  if (digest !== entry.sha256.toLowerCase()) return { ok: false, code: "TOOL_REPLACED", why: `the ${tool} at ${real} has digest ${digest}, not the enrolled ${entry.sha256.toLowerCase()}` };
  return { ok: true, identity: Object.freeze({ tool, path: real, enrolledPath: entry.path, sha256: digest, version: entry.version.trim(), source: "policy" }) };
}

export function trustedScanToolProblem(identity, { ops } = {}) {
  const o = { ...DEFAULT_TOOL_OPS, ...ops };
  try {
    const real = o.realpath(identity.enrolledPath);
    if (real !== identity.path) return { code: "TOOL_REPLACED", detail: `${identity.tool}: ${identity.enrolledPath} now resolves to ${real}, not the ${identity.path} that was verified` };
    const digest = o.digestFile(real);
    if (digest !== identity.sha256) return { code: "TOOL_REPLACED", detail: `${identity.tool}: ${real} was replaced after it was verified (digest ${digest}, verified ${identity.sha256})` };
  } catch (e) { return { code: "TOOL_REPLACED", detail: `${identity.tool}: ${identity.path} can no longer be verified (${e.code ?? e.message})` }; }
  return null;
}

export function enrolledVersionProblem(identity, probeText) {
  const bare = (text) => String(text).trim().replace(/^v(?=\d)/i, "");
  const line = String(probeText ?? "").split(/\r?\n/).find((l) => l.trim()) ?? "";
  if (line.split(/\s+/).some((token) => bare(token) === bare(identity.version))) return null;
  return `${identity.tool} at ${identity.path} answers ${line.trim() ? `"${line.trim().slice(0, 120)}"` : "with no readable version"}, the enrolment names ${identity.version}`;
}

function commandText(d) {
  if (d.internal) return `internal:${d.internal}`;
  const env = Object.keys(d.env ?? {}).sort().map((k) => `${k}=${d.env[k]} `).join("");
  return `${env}${d.tool} ${d.args.join(" ")}`.trim();
}

const SCRIPT_TEXT_LIMIT = 16 * 1024;
const BROKER_TOOLS = new Set(["rustright", "cargo"]);
const ENV_ASSIGNMENT = /^[A-Za-z_][A-Za-z0-9_]*=/;
const COMMAND_WRAPPERS = new Set(["cross-env", "env", "time", "exec", "command", "sudo", "nice", "nohup"]);
const PACKAGE_MANAGERS = new Set(["pnpm", "npm", "yarn"]);
const PACKAGE_RUNNERS = new Set(["npx", "bunx"]);
const RETARGET_FLAGS = new Set(["-r", "--recursive", "-w", "--workspace-root", "--workspaces", "-ws", "--include-workspace-root"]);
const RETARGET_VALUE_OPTIONS = new Set(["-F", "--filter", "--filter-prod", "-C", "--dir", "--prefix", "--workspace"]);
const SAME_DIR_VALUES = new Set([".", "./"]);
const VALUE_OPTIONS = new Set(["--reporter", "--loglevel", "--color", "--workspace-concurrency", "--stream", "--shell-emulator", "--test-pattern"]);

function shellCommands(text) {
  const commands = []; let words = []; let word = ""; let inWord = false; let quote = null;
  const endWord = () => { if (inWord) words.push(word); word = ""; inWord = false; };
  const endCommand = () => { endWord(); if (words.length) commands.push(words); words = []; };
  for (let i = 0; i < text.length; i += 1) {
    const c = text[i];
    if (quote) {
      if (c === quote) quote = null;
      else if (c === "\\" && quote === '"' && i + 1 < text.length) word += text[++i];
      else word += c;
      continue;
    }
    if (c === '"' || c === "'") { quote = c; inWord = true; continue; }
    if (c === "&" || c === "|" || c === ";" || c === "\n" || c === "(" || c === ")") { endCommand(); continue; }
    if (/\s/.test(c)) { endWord(); continue; }
    word += c; inWord = true;
  }
  endCommand();
  return commands;
}

function inspectPackageManager(args, scripts) {
  let i = 0;
  while (i < args.length && args[i].startsWith("-") && args[i] !== "--") {
    const [name, ...inline] = args[i].split("=");
    const value = inline.length ? inline.join("=") : undefined;
    if (RETARGET_FLAGS.has(name)) return {};
    if (RETARGET_VALUE_OPTIONS.has(name)) {
      if (!SAME_DIR_VALUES.has(value ?? args[i + 1])) return {};
      i += value === undefined ? 2 : 1;
    } else i += VALUE_OPTIONS.has(name) && value === undefined ? 2 : 1;
  }
  const sub = args[i];
  if (sub === undefined || sub === "--") return {};
  const rest = args.slice(i + 1);
  if (sub === "exec" || sub === "dlx") return inspectCommand(rest, scripts);
  if (sub === "run" || sub === "run-script" || sub === "rum" || sub === "urun") {
    let j = 0;
    while (j < rest.length && rest[j].startsWith("-") && rest[j] !== "--") j += VALUE_OPTIONS.has(rest[j]) ? 2 : 1;
    return rest[j] !== undefined && rest[j] !== "--" ? { run: rest[j] } : {};
  }
  if (sub === "test" || sub === "t" || sub === "tst") return { run: "test" };
  return Object.hasOwn(scripts, sub) ? { run: sub } : {};
}

function inspectCommand(words, scripts) {
  let i = 0;
  for (let guard = 0; guard < 16; guard += 1) {
    while (i < words.length && ENV_ASSIGNMENT.test(words[i])) i += 1;
    if (i >= words.length) return {};
    const word = path.posix.basename(words[i].replaceAll("\\", "/")).replace(/\.(exe|cmd|bat)$/i, "");
    if (BROKER_TOOLS.has(word)) return { call: word };
    if (PACKAGE_MANAGERS.has(word)) return inspectPackageManager(words.slice(i + 1), scripts);
    if (COMMAND_WRAPPERS.has(word) || PACKAGE_RUNNERS.has(word)) {
      i += 1;
      while (i < words.length && words[i].startsWith("-")) i += 1;
      continue;
    }
    return {};
  }
  return {};
}

export function scriptBrokerCall(scripts, entry = "test", { maxDepth = 8 } = {}) {
  if (scripts === null || typeof scripts !== "object" || Array.isArray(scripts)) return null;
  const textOf = (name) => (Object.hasOwn(scripts, name) && typeof scripts[name] === "string" ? scripts[name].slice(0, SCRIPT_TEXT_LIMIT) : null);
  const seen = new Set();
  const visit = (name, via) => {
    if (via.length >= maxDepth || seen.has(name)) return null;
    seen.add(name);
    for (const part of [`pre${name}`, name, `post${name}`]) {
      const text = textOf(part);
      if (text === null) continue;
      for (const words of shellCommands(text)) {
        const found = inspectCommand(words, scripts);
        if (found.call) return { tool: found.call, via: [...via, part], command: words.join(" ").slice(0, 200) };
        if (found.run !== undefined) {
          const deeper = visit(found.run, [...via, part]);
          if (deeper) return deeper;
        }
      }
    }
    return null;
  };
  return visit(String(entry), []);
}

export function scriptBuildCall(scripts, entry = "test", { maxDepth = 8 } = {}) {
  if (scripts === null || typeof scripts !== "object" || Array.isArray(scripts)) return null;
  const textOf = (name) => (Object.hasOwn(scripts, name) && typeof scripts[name] === "string" ? scripts[name].slice(0, SCRIPT_TEXT_LIMIT) : null);
  const builds = (words) => {
    let i = 0;
    while (i < words.length && (ENV_ASSIGNMENT.test(words[i]) || COMMAND_WRAPPERS.has(path.posix.basename(words[i])) || PACKAGE_RUNNERS.has(path.posix.basename(words[i])))) i += 1;
    const word = path.posix.basename(String(words[i] ?? "").replaceAll("\\", "/")).replace(/\.(exe|cmd|bat)$/i, "");
    if (word === "tsc") return !words.slice(i + 1).some((w) => /^--?noEmit(=true)?$/i.test(w));
    if (!PACKAGE_MANAGERS.has(word)) return false;
    const rest = words.slice(i + 1); const values = new Set(word === "pnpm" ? ["--filter", "-F", "--dir", "-C"] : word === "npm" ? ["--workspace", "-w", "--prefix"] : ["--cwd", "--filter"]);
    for (let j = 0; j < rest.length; j += 1) {
      if (values.has(rest[j])) { j += 1; continue; }
      if (rest[j].startsWith("-") || rest[j] === "run" || rest[j] === "run-script") continue;
      return /^build(:|$)/.test(rest[j]);
    }
    return false;
  };
  const seen = new Set();
  const visit = (name, via) => {
    if (via.length >= maxDepth || seen.has(name)) return null;
    seen.add(name);
    for (const part of [`pre${name}`, name, `post${name}`]) {
      const text = textOf(part);
      if (text === null) continue;
      for (const words of shellCommands(text)) {
        if (builds(words)) return { via: [...via, part], command: words.join(" ").slice(0, 200) };
        const found = inspectCommand(words, scripts);
        if (found.run !== undefined) { const deeper = visit(found.run, [...via, part]); if (deeper) return deeper; }
      }
    }
    return null;
  };
  return visit(String(entry), []);
}

const CARGO_REDIRECT = /--manifest-path|--target-dir|(^|[\s;&|(])(CARGO_TARGET_DIR|CARGO_BUILD_TARGET_DIR)=|(^|[\s;&|(])(cd|pushd)\s/;

const REACH_SAFE_TOOLS = new Set(["tsc", "eslint", "prettier", "biome", "oxlint", "echo", "true"]);
const CARGO_REDIRECT_ARG = /^(--manifest-path|--target-dir|--config)(=|$)|^-[A-Za-z]*[CZ]/;
const CARGO_REACH_SUBCOMMANDS = new Set(["test", "build", "check", "clippy"]);
const PM_BUILTINS = new Set(["install", "i", "add", "ci", "pack", "publish", "version", "link", "unlink", "rebuild", "prune", "update", "up", "upgrade", "uninstall", "remove", "rm", "init", "create", "exec", "dlx", "x", "workspace", "workspaces", "config", "set", "import", "patch", "deploy", "audit", "outdated", "why", "store", "cache", "env", "setup", "self-update", "fetch"]);
const UNQUOTED_SHELL_META = new Set(["\\", "*", "?", "[", "]", "~", "<", ">", "{", "}", "!", "#", "^", "%"]);
function unquotedShellMeta(text) {
  let quote = null;
  for (const c of String(text)) {
    if (quote) { if (c === quote) quote = null; continue; }
    if (c === '"' || c === "'") { quote = c; continue; }
    if (UNQUOTED_SHELL_META.has(c)) return c;
  }
  return null;
}
const PM_DIR_OPTIONS = new Set(["--dir", "-C", "--prefix", "--cwd"]);
const PM_PACKAGE_OPTIONS = new Set(["--filter", "-F", "--filter-prod", "--workspace"]);
const PM_PLAIN_FLAGS = new Set(["-s", "--silent", "--if-present", "--color", "--no-color", "--stream"]);
const PM_VALUE_FLAGS = new Set(["--reporter", "--loglevel"]);

export function cargoReachOf({ unitDir, scripts, declared = null, readScripts = () => null, packageDirOf = () => null, maxDepth = 8 }) {
  const dirs = new Set();
  const seen = new Set();
  const unprovable = (why) => { throw Object.assign(new Error(why), { reach: true }); };
  const walkScript = (dirScripts, name, dir, via) => {
    const key = `${dir}\0${name}`;
    if (seen.has(key)) return;
    if (via.length >= maxDepth) unprovable(`the path to ${dir}'s ${name} (${via.join(" -> ")}) is deeper than ${maxDepth} scripts`);
    seen.add(key);
    for (const part of [`pre${name}`, name, `post${name}`]) {
      if (!Object.hasOwn(dirScripts, part)) continue;
      const text = dirScripts[part];
      if (typeof text !== "string") unprovable(`${dir}'s ${part} script is not text`);
      if (text.length > SCRIPT_TEXT_LIMIT) unprovable(`${dir}'s ${part} script is longer than ${SCRIPT_TEXT_LIMIT} characters`);
      const meta = unquotedShellMeta(text);
      if (meta !== null) unprovable(`${dir}'s ${part} script has an unquoted ${JSON.stringify(meta)}, which a shell would expand or redirect`);
      const step = [...via, dir === unitDir ? part : `${dir}:${part}`];
      for (const words of shellCommands(text)) walkCommand(words, dirScripts, dir, step);
    }
  };
  const walkCommand = (words, dirScripts, dir, via) => {
    const where = `${via.join(" -> ")}`;
    const shown = words.join(" ").slice(0, 120);
    if (words.some((w) => /[`$]/.test(w))) unprovable(`${where} runs \`${shown}\`, whose shell expansion this check cannot follow`);
    if (ENV_ASSIGNMENT.test(words[0])) unprovable(`${where} runs \`${shown}\` with its own environment`);
    const tool = path.posix.basename(words[0].replaceAll("\\", "/")).replace(/\.(exe|cmd|bat)$/i, "");
    if (tool === "cargo" || tool === "rustright") {
      const args = tool === "rustright" ? (words[1] === "cargo" ? words.slice(2) : unprovable(`${where} runs \`${shown}\`, a rustright command other than cargo`)) : words.slice(1);
      const end = args.indexOf("--");
      const own = end === -1 ? args : args.slice(0, end);
      if (own.some((w) => CARGO_REDIRECT_ARG.test(w))) unprovable(`the path to cargo (${where}) redirects it`);
      const sub = own.find((w) => !w.startsWith("-") && !w.startsWith("+"));
      if (!CARGO_REACH_SUBCOMMANDS.has(sub)) unprovable(`${where} runs \`${shown}\`, a cargo command (${sub ?? "none"}) other than ${[...CARGO_REACH_SUBCOMMANDS].join(", ")}`);
      dirs.add(dir);
      return;
    }
    if (PACKAGE_MANAGERS.has(tool)) return walkPackageManager(tool, words.slice(1), dirScripts, dir, via, shown);
    if (REACH_SAFE_TOOLS.has(tool)) return;
    unprovable(`${where} runs \`${shown}\` (${tool}), which this check cannot follow to cargo`);
  };
  const walkPackageManager = (tool, args, dirScripts, dir, via, shown) => {
    const where = `${via.join(" -> ")}`;
    let target = dir;
    let i = 0;
    let retargets = 0;
    const options = () => {
      while (i < args.length && args[i].startsWith("-")) {
        const [name, ...inline] = args[i].split("=");
        const value = inline.length ? inline.join("=") : args[i + 1];
        const width = inline.length ? 1 : 2;
        if (PM_DIR_OPTIONS.has(name) || PM_PACKAGE_OPTIONS.has(name) || ((name === "-w" || name === "--workspace-root") && (tool === "pnpm" || tool === "npm"))) {
          retargets += 1;
          if (retargets > 1) unprovable(`${where}: \`${shown}\` names its package or directory more than once`);
        }
        if (PM_DIR_OPTIONS.has(name)) { if (value === undefined) unprovable(`${where}: \`${shown}\` names no directory`); target = path.posix.normalize(path.posix.join(dir, String(value))); i += width; }
        else if (PM_PACKAGE_OPTIONS.has(name)) { const d = packageDirOf(String(value)); if (d === null || d === undefined) unprovable(`${where}: \`${shown}\` runs a package (${value}) this repository cannot resolve`); target = d; i += width; }
        else if ((name === "-w" || name === "--workspace-root") && tool === "pnpm") { target = "."; i += 1; }
        else if ((name === "-w") && tool === "npm") { const d = packageDirOf(String(value)); if (d === null || d === undefined) unprovable(`${where}: \`${shown}\` runs a workspace (${value}) this repository cannot resolve`); target = d; i += width; }
        else if (PM_PLAIN_FLAGS.has(name) && !inline.length) i += 1;
        else if (PM_VALUE_FLAGS.has(name)) i += width;
        else unprovable(`${where}: \`${shown}\` has an option (${name}) this check does not resolve`);
      }
    };
    options();
    const sub = args[i++];
    if (sub === undefined) unprovable(`${where}: \`${shown}\` runs no script`);
    if (sub === "run" || sub === "run-script" || (sub === "exec" && tool === "pnpm")) options();
    if (target.startsWith("..")) unprovable(`${where}: \`${shown}\` runs outside this repository (${target})`);
    const targetScripts = target === dir ? dirScripts : readScripts(target);
    if (targetScripts === null || targetScripts === undefined) unprovable(`${where}: \`${shown}\` runs scripts of ${target}, which has no readable package.json`);
    const hop = target === dir ? via : [...via, `${tool} ${args.join(" ")}`.slice(0, 120)];
    if (sub === "exec" && tool === "pnpm") {
      if (i >= args.length) unprovable(`${where}: \`${shown}\` executes nothing`);
      return walkCommand(args.slice(i), targetScripts, target, hop);
    }
    let script;
    if (sub === "run" || sub === "run-script") { script = args[i++]; if (script === undefined) unprovable(`${where}: \`${shown}\` names no script`); }
    else if (sub === "test" || sub === "t" || sub === "tst") script = "test";
    else if (!PM_BUILTINS.has(sub) && Object.hasOwn(targetScripts, sub)) script = sub;
    else unprovable(`${where}: \`${shown}\` is a ${tool} command (${sub}) this check cannot follow`);
    if (i < args.length) unprovable(`${where}: \`${shown}\` passes arguments to ${target}'s ${script}`);
    walkScript(targetScripts, script, target, hop);
  };
  if (declared?.call) return { unprovable: "it is declared to reach the broker in ways its scripts do not show (requiresBroker)" };
  try {
    walkScript(scripts ?? {}, "test", unitDir, []);
  } catch (e) {
    if (e.reach) return { unprovable: e.message };
    throw e;
  }
  const list = [...dirs];
  return list.length === 0 ? { none: true } : list.length === 1 ? { dir: list[0] } : { dirs: list };
}

const REQUIRES_BROKER_REASON_LIMIT = 400;
export function declaredBrokerCall(unit, value) {
  if (value === undefined || value === null || value === false) return {};
  const reason = typeof value === "object" && !Array.isArray(value) && typeof value.reason === "string" ? value.reason.replace(/\s+/g, " ").trim() : "";
  if (!reason) return { problem: `ci/gate.config.json npm.${unit}.requiresBroker is ignored: it must be { "reason": "<why this unit's test needs the broker>" } with a non-empty reason; test:npm:${unit} is planned as if it were not there` };
  const text = reason.length > REQUIRES_BROKER_REASON_LIMIT ? `${reason.slice(0, REQUIRES_BROKER_REASON_LIMIT)}...` : reason;
  return { call: { tool: "rustright", via: ["test"], command: `ci/gate.config.json npm.${unit}.requiresBroker: ${text}`, declared: true } };
}

// Frozen evidence: a committed audit pack is a record with its own SHA256SUMS, not code anyone runs from the tree, so
// shellcheck does not read it (an edit to satisfy a lint would break the record). Directories, repository-relative.
export const FROZEN_EVIDENCE_DIRS = Object.freeze(["docs/audits/2026-12-06-release-gate-R2.2/"]);
const frozenEvidence = (f) => FROZEN_EVIDENCE_DIRS.some((d) => String(f).split(path.sep).join("/").startsWith(d));

export function planScans({
  changed = [], contentRoot, liveRoot = contentRoot, trustedRoot = null, exists = fs.existsSync, readFile = (f) => fs.readFileSync(f, "utf8"),
  platform = process.platform, includeTests = true, localCompile = true,
  nativeArch = process.arch,
  quietTests = "local",
  tier = "compile",
  cargoLiveRoot = null,
  targetDirs = null,
  cargoShim = false,
  cargoCommand = ["rustright", "cargo"],
  realpath = (p) => fs.realpathSync(p),
  readBytes = readFile,
  listDir = (d) => { try { return fs.readdirSync(d); } catch { return []; } },
  crateFeatures = {},
  packageFeatures = {},
  e2eCrateDirs = null,
  swiftPackages = {},
  liveExecution = false,
  rustScope = null,
  rustUnits = null, npmUnits = null, cargoDir = ".",
  npmRoots = null,
  rustLock = null,
  rustLocks = null,
  advisoryPin = null,
  crateDependents = null,
  externalInputs = null,
  clippyBatching = false, shardSolo = [],
  classBBatching = false,
  freshnessAdvice = false,
  trackedFiles = null,
  signingReadiness = false,
  brokerAdmissionProbe = false,
  preSidecarFastDiag = false,
} = {}) {
  if (!contentRoot) throw new TypeError("planScans: contentRoot is required");
  if (!Array.isArray(cargoCommand) || cargoCommand.length === 0 || !["rustright", "cargo"].includes(cargoCommand[0]) || cargoCommand.slice(1).some((a) => a !== "cargo")) {
    throw new TypeError('planScans: cargoCommand must be ["rustright", "cargo"] or ["cargo"]');
  }
  const refusals = []; const accepted = [];
  for (const raw of new Set(changed)) {
    const c = containedPath(raw, contentRoot);
    if (c.refused) refusals.push({ raw: String(raw), why: c.refused });
    else accepted.push(c.path);
  }
  const files = [];
  let realRoot = null; let realRootError = null;
  try { realRoot = realpath(contentRoot); } catch (e) { realRootError = e; }
  for (const f of new Set(accepted)) {
    const abs = path.join(contentRoot, f);
    if (!exists(abs)) continue;
    let real = null;
    try { if (!realRoot) throw realRootError ?? new Error("no real content root"); real = realpath(abs); } catch (e) { refusals.push({ raw: f, why: `real path cannot be resolved (${e.message})` }); continue; }
    const rel = path.relative(realRoot, real);
    if (rel === ".." || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)) { refusals.push({ raw: f, why: "real path (symlink) leaves the content root" }); continue; }
    files.push(f);
  }
  const bytesDigest = (f) => {
    const abs = path.join(contentRoot, f);
    let id = null; try { const st = fs.statSync(abs, { bigint: true }); id = `${abs}\0${st.ino}\0${st.size}\0${st.mtimeNs}`; } catch {  }
    if (id && PLAN_DIGEST_MEMO.has(id)) return PLAN_DIGEST_MEMO.get(id);
    let d; try { d = sha256(readBytes(abs)); } catch { return "unreadable"; }
    if (id) PLAN_DIGEST_MEMO.set(id, d);
    return d;
  };
  const inputDigest = sha256(canonicalJson({ files: [...files].sort().map((f) => [f, bytesDigest(f)]), refused: refusals.map((r) => r.raw).sort() }));
  const under = (prefix) => files.filter((f) => f.startsWith(prefix));
  if (!["compile", "release"].includes(tier)) throw new Error(`planScans: tier must be compile or release, not ${JSON.stringify(tier)}`);
  let scans = []; const notes = []; const qualifyOwed = [];
  if (cargoLiveRoot) notes.push(`broker host: class A cargo reads run in the snapshot with the host's real cargo, never through the broker (GC-A11); class B compiles go to the broker as seam requests from the snapshot (reset plan section 3) when the seam is wired, else as carried requests started from the primary checkout ${cargoLiveRoot} (uncommitted edits there never reach a scan)`);
  const snapshotTargets = targetDirs ? { RK_SNAPSHOT_TARGETS: canonicalJson(targetDirs) } : {};
  const add = (d) => {
    const entry = { root: "live", args: [], ...d, env: { ...snapshotTargets, ...(d.env ?? {}) } };
    entry.command = commandText(entry);
    scans.push(entry);
  };
  const A = SCAN_CLASS.A; const B = SCAN_CLASS.B;
  const refuse = (what, why, unit = null) => add({ id: `path-policy:${sha256(`${what}\0${why}`).slice(0, 12)}`, class: A, internal: "refuse", detail: `${what}: ${why}; refused, never run`, ...(unit ? { unit } : {}) });
  for (const r of refusals) refuse(`changed path ${JSON.stringify(r.raw)}`, r.why);
  const safeUnits = (names, kind) => names.filter((n) => {
    if (SAFE_UNIT_NAME.test(kind === "crate" ? crateOf(n) : n)) return true;
    refuse(`${kind} directory name ${JSON.stringify(n)}`, "not a plain name");
    return false;
  });
  const cleanDir = (d) => { const n = path.posix.normalize(posix(String(d))).replace(/\/+$/, ""); return n === "" ? "." : n; };
  const SAFE_UNIT_DIR = /^(?:\.|[A-Za-z0-9_@+.-]+(?:\/[A-Za-z0-9_@+.-]+)*)$/;
  const plainDir = (d) => !ABSOLUTE_PATH.test(d) && !d.split("/").includes("..") && SAFE_UNIT_DIR.test(d);
  const cargoWs = cleanDir(cargoDir);
  if (!plainDir(cargoWs)) throw new TypeError("planScans: cargoDir must be a plain repository-relative directory");
  const refusedScan = (error) => ({ tool: "node", args: ["-e", `console.error(${JSON.stringify(String(error.message))}); process.exit(1)`] });
  const cargoBase = (ws, args, { raw = false } = {}) => { let argv; try { argv = oneOutput(raw ? args : everyFailure(args), { platform, arch: nativeArch }); } catch (error) { return { ...refusedScan(error), ...(ws !== "." ? { cwd: ws } : {}) }; } return { tool: cargoCommand[0], args: [...cargoCommand.slice(1), ...argv], ...(ws !== "." ? { cwd: ws } : {}), ...(targetDirs?.[ws] ? { env: { CARGO_TARGET_DIR: targetDirs[ws] } } : {}) }; };
  const cargoIn = (ws, ...args) => ({ ...cargoBase(ws, args), ...(cargoLiveRoot ? { root: "cargoLive" } : {}) });
  const cargoTestIn = (ws, ...args) => ({ ...cargoBase(ws, [...args, "--message-format=json"], { raw: true }), root: "cargoLive" });
  const e2eCompileIn = (ws, ...args) => ({ ...cargoBase(ws, [...args, "--message-format=json"], { raw: true }), ...(cargoLiveRoot ? { root: "cargoLive" } : {}) });
  const cargoReadIn = (ws, ...args) => cargoBase(ws, args);
  const unitMap = (units, kind) => {
    if (units === null) return null;
    if (!Array.isArray(units)) throw new TypeError(`planScans: ${kind}Units must be an array of { name, dir }`);
    const map = new Map();
    for (const u of units) {
      if (typeof u?.name !== "string" || typeof u?.dir !== "string") throw new TypeError(`planScans: every ${kind} unit needs a string name and dir`);
      if (map.has(u.name)) throw new TypeError(`planScans: duplicate ${kind} unit ${u.name}`);
      const dir = cleanDir(u.dir);
      if (!plainDir(dir)) { refuse(`${kind} unit ${JSON.stringify(u.name)} directory ${JSON.stringify(u.dir)}`, "not a plain repository-relative path"); continue; }
      const entry = { dir, publish: u.publish !== false };
      if (kind === "npm") {
        entry.root = ".";
        if (u.root !== undefined) {
          if (typeof u.root !== "string") throw new TypeError(`planScans: npm unit ${u.name} needs a string root`);
          const r = cleanDir(u.root);
          if (!plainDir(r) || !(r === "." || dir === r || dir.startsWith(`${r}/`))) { refuse(`npm unit ${JSON.stringify(u.name)} root ${JSON.stringify(u.root)}`, "not a plain repository-relative directory that holds the unit"); continue; }
          entry.root = r;
        }
      }
      if (kind === "rust") {
        if (u.crate !== undefined && typeof u.crate !== "string") throw new TypeError(`planScans: rust unit ${u.name} needs a string crate`);
        entry.crate = u.crate ?? u.name;
        entry.cargoDir = cargoWs;
        if (u.cargoDir !== undefined) {
          if (typeof u.cargoDir !== "string") throw new TypeError(`planScans: rust unit ${u.name} needs a string cargoDir`);
          entry.cargoDir = cleanDir(u.cargoDir);
          if (!plainDir(entry.cargoDir)) { refuse(`rust unit ${JSON.stringify(u.name)} cargoDir ${JSON.stringify(u.cargoDir)}`, "not a plain repository-relative path"); continue; }
        }
      }
      map.set(u.name, entry);
    }
    return map;
  };
  const rustMap = unitMap(rustUnits, "rust"); const npmMap = unitMap(npmUnits, "npm");
  let pnpmRoots = ["."];
  if (npmRoots !== null) {
    if (!Array.isArray(npmRoots)) throw new TypeError("planScans: npmRoots must be null or an array of repository-relative directories");
    const set = new Set(npmMap ? [...npmMap.values()].map((u) => u.root) : []);
    for (const raw of npmRoots) {
      const r = cleanDir(String(raw));
      if (plainDir(r)) set.add(r); else refuse(`pnpm root ${JSON.stringify(raw)}`, "not a plain repository-relative path");
    }
    pnpmRoots = [...set].sort();
  }
  const rootOfUnit = (n) => (npmRoots !== null && npmMap ? npmMap.get(n).root : ".");
  const rootOfFile = (f) => {
    let best = null;
    for (const r of pnpmRoots) if ((r === "." || f.startsWith(`${r}/`)) && (best === null || r.length > best.length)) best = r;
    return best;
  };
  const perWorkspaceIds = Array.isArray(rustUnits) && rustUnits.some((u) => u?.cargoDir !== undefined);
  const wsLabel = (ws) => {
    if (rustMap) for (const [name, u] of rustMap) if (u.cargoDir === ws && name === u.crate && ws === `crates/${u.crate}`) return name;
    return ws;
  };
  const wsIdSuffix = (ws) => (perWorkspaceIds && ws !== "." ? `:${wsLabel(ws)}` : "");
  const wsOf = (n) => (rustMap ? rustMap.get(n).cargoDir : cargoWs);
  const crateOf = (n) => (rustMap?.get(n)?.crate ?? n);
  const manifestTextOf = (n) => { try { return readFile(path.join(contentRoot, rustDir(n), "Cargo.toml")); } catch { return null; } };
  const featuresOf = (n) => {
    const key = crateFeatures?.[n] !== undefined ? n : crateOf(n);
    return effectiveCrateFeatures({ crateFeatures: { [key]: crateFeatures?.[key] ?? {} }, units: [key], manifestOf: () => manifestTextOf(n) })[key];
  };
  const platformSkipped = new Set();
  const outOfScope = (n) => {
    if (crateRunsOn(featuresOf(n), platform)) return false;
    if (!platformSkipped.has(n)) { platformSkipped.add(n); notes.push(`${crateOf(n)} is scoped to ${featuresOf(n).platforms.join(", ")} (ci/gate.config.json platforms); its compile and test scans are not planned on ${platform} and run on the scoped host`); }
    return true;
  };
  const workspaces = rustMap && rustMap.size ? [...new Set([...rustMap.values()].map((u) => u.cargoDir))].sort() : (exists(path.join(contentRoot, cargoWs === "." ? "Cargo.toml" : `${cargoWs}/Cargo.toml`)) ? [cargoWs] : []);
  const lockOf = (ws) => (rustLocks?.[ws] instanceof Map ? rustLocks[ws] : ws === cargoWs && rustLock instanceof Map ? rustLock : null);
  const rustDir = (n) => (rustMap ? rustMap.get(n).dir : `crates/${n}`);
  const npmDir = (n) => (npmMap ? npmMap.get(n).dir : `packages/${n}`);
  const inDir = (dir, f) => (dir === "." ? f : `${dir}/${f}`);
  const unitOf = (map, f) => {
    let best = null; let score = -1;
    for (const [name, u] of map) {
      const s = u.dir === "." ? 0 : u.dir.length;
      if ((u.dir === "." || f === u.dir || f.startsWith(`${u.dir}/`)) && s > score) { best = name; score = s; }
    }
    return best;
  };

  let upstream = {}; let patched = {};
  try {
    const manifest = JSON.parse(readFile(path.join(contentRoot, "vendor/upstream-files.json")));
    upstream = manifest.files ?? {}; patched = manifest.patched ?? {};
  } catch {  }
  const DIGEST = /^[0-9a-f]{64}$/;
  const verbatimUpstream = (f) => f.startsWith("vendor/") && typeof upstream[f] === "string" && bytesDigest(f) === upstream[f];
  const recordedPatch = (f) => f.startsWith("vendor/") && DIGEST.test(patched[f]?.base ?? "") && typeof patched[f]?.note === "string"
    && patched[f].note.startsWith("vendor/") && DIGEST.test(patched[f]?.sha256 ?? "") && bytesDigest(f) === patched[f].sha256;
  let fixtureFiles = {};
  if (exists(path.join(contentRoot, ".rightkit/fixture-files.json"))) {
    try {
      const manifest = JSON.parse(readFile(path.join(contentRoot, ".rightkit/fixture-files.json")));
      if (manifest?.schema !== 1 || !manifest.files || typeof manifest.files !== "object" || Array.isArray(manifest.files)) throw new Error("schema 1 with a files object is required");
      for (const [f, row] of Object.entries(manifest.files)) {
        if (!/^[0-9a-f]{64}$/.test(row?.sha256 ?? "")) throw new Error(`${f}: sha256 must be 64 lowercase hex characters`);
        if (typeof row?.note !== "string" || !row.note.trim()) throw new Error(`${f}: a note saying why the file is malformed is required`);
        if (f.startsWith("/") || f.split("/").includes("..")) throw new Error(`${f}: paths are repository-relative`);
      }
      fixtureFiles = manifest.files;
    } catch (error) { refuse(".rightkit/fixture-files.json", error.message); }
  }
  const declaredFixture = (f) => Object.hasOwn(fixtureFiles, f) && bytesDigest(f) === fixtureFiles[f].sha256;
  const generatedRust = (f) => {
    let head = "";
    try { head = readFile(path.join(contentRoot, f)).split("\n", 5).join("\n"); } catch { return false; }
    return /@generated\b|automatically generated by rust-bindgen\b/.test(head);
  };
  const rustFiles = files.filter((f) => f.endsWith(".rs") && !verbatimUpstream(f) && !recordedPatch(f) && !generatedRust(f) && !declaredFixture(f));
  const byEdition = new Map();
  const editionOf = rustEditionResolver({ contentRoot, exists, readFile });
  const refusedEditions = new Set();
  for (const f of rustFiles) {
    const found = editionOf(f);
    if (found.problem) {
      if (!refusedEditions.has(found.manifest)) { refusedEditions.add(found.manifest); refuse(`rustfmt edition of ${found.manifest}`, found.problem); }
      continue;
    }
    byEdition.set(found.edition, [...(byEdition.get(found.edition) ?? []), f]);
  }
  for (const [edition, group] of [...byEdition].sort((a, b) => (a[0] < b[0] ? -1 : 1))) {
    for (const [i, bucket] of rustfmtBuckets(group).entries()) {
      add({ id: `rustfmt:${edition}${i ? `:${i + 1}` : ""}`, class: A, tool: "rustfmt", args: ["--check", "--edition", edition, ...bucket], root: "content" });
    }
  }
  for (const f of files.filter((f) => /\.(mjs|cjs|js)$/.test(f) && !f.includes("node_modules") && !declaredFixture(f)).sort()) {
    add({ id: `node-check:${f}`, class: A, tool: "node", args: ["--check", f], root: "content" });
  }
  const jsonFiles = files.filter((f) => f.endsWith(".json") && !f.includes("node_modules") && !declaredFixture(f)).sort();
  if (jsonFiles.length) add({ id: "json-parse", class: A, internal: "json-parse", files: jsonFiles });
  const tomlFiles = files.filter((f) => f.endsWith(".toml") && !f.includes("node_modules") && !declaredFixture(f)).sort();
  if (tomlFiles.length) add({ id: "toml-parse", class: A, internal: "toml-parse", files: tomlFiles });
  const yamlFiles = files.filter((f) => /^\.github\/.+\.ya?ml$/.test(f)).sort();
  if (yamlFiles.length) add({ id: "yaml-parse", class: A, internal: "yaml-parse", files: yamlFiles });

  if (exists(path.join(contentRoot, "packages/release/rightkit-ownership.json")) && exists(path.join(contentRoot, "crates/rightkit-ownership/catalog/ownership-catalog.json"))) {
    add({ id: "ownership-catalog", class: A, internal: "ownership-catalog", files: ["packages/release/rightkit-ownership.json", "crates/rightkit-ownership/catalog/ownership-catalog.json"] });
  }
  const f7Files = Array.isArray(trackedFiles) && trackedFiles.length ? trackedFiles : files;
  const f7Configs = f7Files.filter((f) => /(^|\/)right-release\.config\.(?:json|mjs)$/.test(f)).sort();
  const f7Cargo = f7Files.filter((f) => /(^|\/)Cargo\.toml$/.test(f)).sort();
  const f7Receipts = f7Files.filter((f) => /(^|\/)\.right-release\/(?!\.gitkeep$)|(?:^|\/)(?:signing-receipt[^/]*|[^/]*\.sig-receipt|mac-signing-receipt|win-signing-receipt)\.json$|\.receipt\.json$/i.test(f)).sort();
  if (brokerAdmissionProbe) add({ id: "broker-admission-probe", class: A, internal: "broker-admission-probe", uncacheable: true });
  if (signingReadiness || (tier === "release" && f7Configs.length > 0)) {
    add({ id: "signing-notary-readiness", class: A, internal: "signing-notary-readiness", hasMacTarget: hasMacReleaseTarget(contentRoot, f7Configs, readFile), tier, uncacheable: true });
  }
  if (f7Configs.length > 0 && f7Cargo.length > 0) {
    add({ id: "qa-runner-version", class: A, internal: "qa-runner-version", files: [...new Set([...f7Configs, ...f7Cargo])].sort() });
  }
  if (f7Receipts.length > 0 || f7Configs.length > 0) {
    add({ id: "signing-receipt-in-snapshot", class: A, internal: "signing-receipt-in-snapshot", files: [...new Set([...f7Configs, ...f7Receipts])].sort() });
  }
  const f7FeedFiles = ["packages/release/rightkit-versions.json", "packages/build-control-policy/src/ownership-session-versions.json", "packages/lint/package.json", "packages/lint/rules/rust.toml", "rightkit-lint.json"].filter((f) => exists(path.join(contentRoot, f)));
  const f7WorkspaceLintFiles = f7Cargo.filter((f) => {
    try { return /^\s*\[workspace\.lints\b/m.test(String(readFile(path.join(contentRoot, f)))); } catch { return false; }
  });
  if (f7FeedFiles.length > 0 || f7WorkspaceLintFiles.length > 0) {
    add({ id: "rightkit-version-feed", class: A, internal: "rightkit-version-feed", tier, files: [...new Set([...f7FeedFiles, ...f7WorkspaceLintFiles])].sort() });
  }
  const wsRel = (ws, f) => (ws === "." ? f : f.startsWith(`${ws}/`) ? f.slice(ws.length + 1) : null);
  const wideWs = new Set(workspaces.filter((ws) => ancestorConfigChanged(ws, files) || files.some((f) => { const r = wsRel(ws, f); return r !== null && WORKSPACE_RUST_FILE.test(r); })));
  const wideJsRoots = new Set(pnpmRoots.filter((r) => files.some((f) => { const rel = wsRel(r, f); return rel !== null && WORKSPACE_JS_FILE.test(rel); })));
  const wideCrates = wideWs.size ? (rustMap ? [...rustMap.keys()].filter((n) => wideWs.has(wsOf(n))) : listDir(path.join(contentRoot, "crates"))).filter((n) => !rustScope || rustScope.has(n)) : [];
  if (wideWs.size && rustScope) notes.push(`workspace Rust change reaches ${wideCrates.length} crate(s) through the lock graph`);
  const externalUnits = rustMap && externalInputs ? Object.entries(externalInputs).flatMap(([dir, names]) => (files.some((f) => f === dir || f.startsWith(`${dir.replace(/\/+$/, "")}/`)) ? names : [])).filter((n) => rustMap.has(n)) : [];
  const sharedUnits = rustMap && files.some((f) => SHARED_RUST_SCOPE_FILE.test(f)) ? [...rustMap.keys()] : [];
  if (sharedUnits.length) notes.push(`a shared build input changed (${files.filter((f) => SHARED_RUST_SCOPE_FILE.test(f)).join(", ")}); every Rust unit is in scope`);
  const crateNames = safeUnits([...new Set([...(rustMap ? files.map((f) => unitOf(rustMap, f)).filter(Boolean) : under("crates/").map((f) => f.split("/")[1])), ...wideCrates, ...externalUnits, ...sharedUnits])].filter((n) => exists(path.join(contentRoot, rustDir(n), "Cargo.toml"))).sort(), "crate");
  const wsOfFile = (f) => { let best = null; for (const ws of workspaces) if ((ws === "." || f.startsWith(`${ws}/`)) && (best === null || ws.length > best.length)) best = ws; return best; };
  const configWs = new Set();
  for (const f of files) {
    const isConfig = CONFIG_CRATE_FILE.test(f); const ws = wsOfFile(f);
    if (ws !== null) { if (isConfig || ANCESTOR_DENY_FILE.test(wsRel(ws, f) ?? "")) configWs.add(ws); }
    else if (isConfig && workspaces.length === 1) configWs.add(workspaces[0]);
  }
  for (const ws of workspaces) if (ancestorConfigChanged(ws, files) || ancestorConfigChanged(ws, files, ANCESTOR_DENY_FILE)) configWs.add(ws);
  const rustConfigChanged = configWs.size > 0;
  const rustTouched = crateNames.length > 0 || rustConfigChanged;
  const touchedWs = [...new Set([...crateNames.map(wsOf), ...configWs])].sort();
  const npmOwner = (f) => {
    const n = unitOf(npmMap, f);
    if (n !== null && npmMap.get(n).dir === "." && rustMap) { const r = unitOf(rustMap, f); if (r !== null && rustMap.get(r).dir !== ".") return null; }
    return n;
  };
  const pkgNames = safeUnits([...new Set([...(npmMap ? files.map(npmOwner).filter(Boolean) : under("packages/").map((f) => f.split("/")[1])), ...(wideJsRoots.size ? (npmMap ? [...npmMap.keys()].filter((n) => wideJsRoots.has(rootOfUnit(n))) : wideJsRoots.has(".") ? listDir(path.join(contentRoot, "packages")) : []) : [])])].filter((n) => exists(path.join(contentRoot, npmDir(n), "package.json"))).sort(), "package");
  const jsRoots = [...new Set([...pkgNames.map(rootOfUnit), ...files.filter((f) => JS_TOOLING_FILE.test(f)).map(rootOfFile).filter((r) => r !== null)])].sort();

  const workflowFiles = files.filter((f) => /^\.github\/workflows\/[^/]+\.ya?ml$/.test(f)).sort();
  const actionlintConfig = exists(path.join(contentRoot, ".github/actionlint.yaml")) ? ["-config-file", ".github/actionlint.yaml"] : [];
  if (workflowFiles.length) add({ id: "actionlint", class: A, tool: "actionlint", requires: ["shellcheck"], args: [...actionlintConfig, ...workflowFiles], root: "content", runScriptLimit: { files: workflowFiles, bytes: RUN_SCRIPT_LIMIT_BYTES } });
  const otherShell = (f) => { try { return /^#!.*\b(zsh|fish|pwsh|powershell)\b/.test(String(readFile(path.join(contentRoot, f))).split("\n", 1)[0]); } catch { return false; } };
  const shellFiles = files.filter((f) => /\.(sh|bash)$/.test(f) && !/(^|\/)node_modules\//.test(f) && !frozenEvidence(f) && !otherShell(f)).sort();
  if (shellFiles.length) add({ id: "shellcheck", class: A, tool: "shellcheck", args: ["--format=gcc", "--external-sources", ...shellFiles], root: "content" });

  if (exists(path.join(contentRoot, "ci/advisory-exceptions.json"))) add({ id: "advisory-exceptions", class: A, internal: "advisory-exceptions" });
  if (freshnessAdvice && exists(path.join(contentRoot, ".rightkit/update.json"))) add({ id: "dependency-freshness", class: A, internal: "dependency-freshness", advise: true });
  for (const ws of workspaces) {
    if (typeof ws !== "string") continue;
    const dir = ws === "." ? "" : ws;
    const ignores = ["deny.toml", ".cargo/audit.toml"].some((f) => { try { return /\bignore\s*=\s*\[[^\]]*[^\]\s][^\]]*\]/s.test(stripTomlComments(readFile(path.join(contentRoot, dir, f)))); } catch { return false; } });
    if (ignores && !(dir === "" && exists(path.join(contentRoot, "ci/advisory-exceptions.json")))) add({ id: `advisory-exceptions${dir ? `:${wsLabel(ws)}` : ""}`, class: A, internal: "advisory-exceptions", dir, exceptionsFile: ".rightkit/advisory-exceptions.json" });
  }
  if (files.some((f) => SUITE_API_INPUT.test(f)) && exists(path.join(contentRoot, "contracts/right-suite-api.v1.json"))) {
    const home = trustedRoot ?? (path.resolve(liveRoot) !== path.resolve(contentRoot) ? liveRoot : contentRoot);
    if (inTreeGate(home, exists)) add({ id: "suite-api", class: A, internal: "suite-api" });
    else notes.push("suite-api: RightKit's own generator contract runs from the in-tree gate and CI, not from this installed copy");
  }
  if (rustTouched) {
    for (const ws of touchedWs) add({ id: `cargo-metadata${wsIdSuffix(ws)}`, class: A, ...cargoReadIn(ws, ...metadataArgs({ noDeps: false }), "--offline") });
    for (const name of crateNames.filter((n) => rustMap?.get(n).publish !== false)) add({ id: rustScanId.packageList(name), class: A, ...cargoReadIn(wsOf(name), "package", "-p", crateOf(name), "--list", "--allow-dirty", "--locked") });
  }
  for (const ws of [...configWs].sort()) {
    const pin = advisoryPin ?? (advisoryPin = readAdvisoryPin());
    const pinEnv = { RK_ADVISORY_DB_COMMIT: pin.commit };
    add({ id: `cargo-deny${wsIdSuffix(ws)}`, class: A, ...cargoReadIn(ws, "deny", "--frozen", "--metadata-path", "{advisoryMetadata}", "--config", "{advisoryDenyConfig}", "check"), env: pinEnv, advisoryDb: "deny", advisoryPin: pin });
    add({ id: `cargo-audit${wsIdSuffix(ws)}`, class: A, ...cargoReadIn(ws, "audit", "--db", "{advisoryDb}", "--no-fetch"), env: pinEnv, advisoryDb: "audit", advisoryPin: pin });
    if (exists(path.join(contentRoot, inDir(ws, "Cargo.lock")))) add({ id: `ghsa-audit${wsIdSuffix(ws)}`, class: A, internal: "ghsa-audit", lockFile: inDir(ws, "Cargo.lock"), ...(ws === "." ? {} : { cwd: ws }) });
  }
  const LEVELS = ["low", "moderate", "high", "critical"];
  const consumerAuditFlags = (r) => {
    let scripts = {};
    try { scripts = JSON.parse(readFile(path.join(contentRoot, r, "package.json"))).scripts ?? {}; } catch {  }
    const declared = [];
    for (const cmd of Object.values(scripts)) {
      const m = /^\s*pnpm\s+audit((?:\s+(?:--prod|--dev|--audit-level(?:=|\s+)(?:low|moderate|high|critical)))*)\s*$/.exec(String(cmd));
      if (!m) continue;
      const words = m[1].trim().split(/\s+|=/).filter(Boolean);
      const at = words.indexOf("--audit-level");
      const scope = words.includes("--prod") && !words.includes("--dev") ? "--prod" : words.includes("--dev") && !words.includes("--prod") ? "--dev" : null;
      declared.push({ scope, level: at < 0 ? 0 : LEVELS.indexOf(words[at + 1]) });
    }
    if (!declared.length) return [];
    const scope = declared.every((d) => d.scope === declared[0].scope) ? declared[0].scope : null;
    const level = Math.min(...declared.map((d) => d.level));
    return [...(scope ? [scope] : []), ...(level > 0 ? ["--audit-level", LEVELS[level]] : [])];
  };
  for (const r of jsRoots) {
    const where = r === "." ? {} : { cwd: r }; const suffix = r === "." ? "" : `:${r}`;
    add({ id: `pnpm-lockfile${suffix}`, class: A, tool: "pnpm", args: ["install", "--frozen-lockfile", "--lockfile-only", "--ignore-pnpmfile", "--ignore-scripts"], env: PNPM_NO_HOOKS_ENV, root: "content", ...where });
    add({ id: `pnpm-audit${suffix}`, class: A, tool: "pnpm", args: ["audit", ...consumerAuditFlags(r)], env: PNPM_NO_HOOKS_ENV, root: "content", ...where });
  }
  const crateDirs = crateNames.map(rustDir); const pkgDirs = pkgNames.map(npmDir);
  const withChangelog = crateNames.filter((n) => exists(path.join(contentRoot, rustDir(n), "CHANGELOG.md")) && exists(path.join(contentRoot, rustDir(n), "Cargo.toml")));
  for (const name of withChangelog) add({ id: rustScanId.changelog(name), class: A, internal: "changelog-version", files: [inDir(rustDir(name), "Cargo.toml"), inDir(rustDir(name), "CHANGELOG.md")] });
  if (crateDirs.length || pkgDirs.length) {
    add({ id: "license", class: A, internal: "license", files: [...crateDirs.map((d) => inDir(d, "Cargo.toml")), ...pkgDirs.map((d) => inDir(d, "package.json"))] });
  }
  add({ id: "secret-scan", class: A, internal: "secret-scan", dirs: ["."] });

  if (exists(path.join(contentRoot, "scripts/generate-index.mjs")) && files.some((f) => GENERATOR_INPUT.test(f))) {
    const trusted = (liveExecution || path.resolve(liveRoot) !== path.resolve(contentRoot)) && exists(path.join(liveRoot, "scripts/generate-index.mjs"));
    add({
      id: "generated-docs", class: A, executes: true, tool: "node", args: ["scripts/generate-index.mjs", "--check", "--root", "{contentRoot}"],
      ...(trusted ? {} : { deferred: "requires a trusted-root run: the generator is repository code and no separate trusted checkout provides it; the content root's copy is never executed" }),
    });
  }
  let repoChecks = false;
  try { repoChecks = typeof JSON.parse(readFile(path.join(contentRoot, "package.json"))).scripts?.["repo-checks"] === "string"; } catch { repoChecks = false; }
  if (repoChecks) add({ id: "repo-checks", class: B, executes: true, uncacheable: true, classReason: "the repository's declared checks execute its own code and run after class A", tool: "pnpm", args: ["run", "repo-checks"], env: PNPM_RUN_ENV, root: "content" });
  const clippyEntries = []; const coverageCrates = [];
  for (const name of crateNames) {
    if (outOfScope(name)) continue;
    const own = featuresOf(name);
    const crate = crateOf(name);
    const declared = (() => { const t = manifestTextOf(name); return typeof t === "string" ? allFeatureNamesOf(t) : null; })();
    const { lintSets, baseSets, crossSets, defaultCheck, checkSets, none } = rustCratePlan(own, platform, crate, declared);
    const unlinted = unlintedFeatures(own, crate);
    coverageCrates.push({ name, manifest: inDir(rustDir(name), "Cargo.toml"), sets: rustCoverageSets(own, crate), ...(Object.keys(unlinted).length ? { unlinted } : {}) });
    if (none) { notes.push(`${crate}: every declared feature set is scoped to other hosts (ci/gate.config.json featureSets hosts); its compile scans are not planned on ${platform}`); continue; }
    const ws = wsOf(name);
    if (defaultCheck) add({ id: rustScanId.check(name), class: B, batchUnit: name, ...cargoIn(ws, ...checkArgs(crate, { locked: true })) });
    checkSets.forEach((set, i) => add({ id: rustScanId.checkFeatures(name, i), class: B, batchUnit: name, ...cargoIn(ws, ...checkArgs(crate, { features: set, locked: true })) }));
    if (clippyBatching) lintSets.forEach((set) => clippyEntries.push({ name, crate, ws, set, count: lintSets.length, env: targetDirs?.[ws] ?? null }));
    else lintSets.forEach((set, i) => add({ id: rustScanId.clippy(name, lintSets.length, i), class: B, batchUnit: name, ...cargoIn(ws, ...clippyArgs(crate, { features: set, locked: true })) }));
    for (const target of scopedCrossTargets(own, platform)) {
      const crossEnv = crossCompileEnv(target);
      crossSets.forEach((set) => {
        const id = `${rustScanId.clippy(name, baseSets.length, baseSets.indexOf(set))}@${target}`;
        if (!crossEnv) { add({ id, class: B, tool: "node", args: ["-e", `console.error("RK_CROSS_CC_UNPROVISIONED: the zig C toolchain for ${target} is not provisioned; run node scripts/ci/provision-zig.mjs <managed data root>/zig (or set RIGHTKIT_CROSS_CC_DIR)"); process.exit(1)`] }); return; }
        const scan = cargoIn(ws, ...clippyArgs(crate, { features: set, locked: true, target }));
        add({ id, class: B, batchUnit: name, ...scan, env: { ...(scan.env ?? {}), ...crossEnv } });
      });
    }
    if (exists(path.join(contentRoot, rustDir(name), "src", "lib.rs"))) {
      { const scan = cargoIn(ws, "doc", "--no-deps", "--lib", "-p", crate, ...lintSets[0], "--locked"); add({ id: rustScanId.doc(name), class: B, batchUnit: name, ...scan, env: { ...(scan.env ?? {}), RUSTDOCFLAGS: DOC_RUSTDOCFLAGS } }); }
    }
  }
  const featureful = coverageCrates.filter((c) => { const t = manifestTextOf(c.name); return typeof t === "string" && ((allFeatureNamesOf(t)?.length ?? 1) > 0 || c.unlinted !== undefined); });
  if (featureful.length) add({ id: "feature-coverage", class: A, internal: "feature-coverage", crates: featureful });
  if (clippyBatching && clippyEntries.length) {
    const sidecarBound = new Set(clippyEntries.filter((e) => sidecarBoundCrate({ dir: path.join(contentRoot, rustDir(e.name)), exists, readFile }).bound).map((e) => e.name));
    const plan = clippyBatchPlan(clippyEntries, { solo: [], separate: new Map(),
      sidecarBound, toolchain: cargoCommand.join(" ") });
    for (const b of plan.batches) add({ id: b.id, class: B, batch: { units: b.units, order: b.order, reason: b.reason }, ...cargoIn(b.ws, ...clippyArgs(b.crates, { features: b.set, locked: true })) });
    notes.push(...plan.notes);
  }
  const inScope = new Set(crateNames); const planned = new Set();
  for (const ws of [...new Set(crateNames.map(wsOf))].sort()) {
    const lock = lockOf(ws);
    if (!lock) continue;
    const memo = new Map();
    const scoped = crateNames.filter((n) => wsOf(n) === ws).map(crateOf);
    const workspace = (rustMap ? [...rustMap.keys()] : listDir(path.join(contentRoot, "crates"))).filter((n) => wsOf(n) === ws);
    const dependents = safeUnits(workspace.filter((n) => !inScope.has(n) && !outOfScope(n) && exists(path.join(contentRoot, rustDir(n), "Cargo.toml")) && scoped.some((t) => reach(lock, crateOf(n), memo).has(t))).sort(), "crate");
    for (const name of dependents) { planned.add(name); add({ id: `check-dependent:${name}`, class: B, batchUnit: name, ...cargoIn(ws, ...checkArgs(crateOf(name), { locked: true })) }); }
  }
  if (typeof crateDependents === "function" && rustMap && crateNames.length) {
    const across = [...crateDependents(new Set(crateNames))].filter((n) => !inScope.has(n) && !planned.has(n) && rustMap.has(n) && !outOfScope(n) && exists(path.join(contentRoot, rustDir(n), "Cargo.toml"))).sort();
    for (const name of safeUnits(across, "crate")) add({ id: `check-dependent:${name}`, class: B, batchUnit: name, ...cargoIn(wsOf(name), ...checkArgs(crateOf(name), { locked: true })) });
  }
  const hasConfig = (dir, names) => ancestorDirsOf(dir).some((d) => names.some((f) => exists(path.join(liveRoot, inDir(d, f)))));
  const workspaceDirs = [...new Set([...(npmMap ? [...npmMap.values()].map((u) => u.dir) : []), ...listDir(path.join(liveRoot, "packages")).map((n) => `packages/${n}`)])].sort();
  const manifestOf = (dir) => { try { return JSON.parse(readFile(path.join(liveRoot, dir, "package.json")).replace(/^﻿/, "")); } catch { return null; } };
  const workspaceNames = new Map(workspaceDirs.map((d) => [manifestOf(d)?.name, d]).filter(([n]) => typeof n === "string"));
  const siblingsOf = (dir) => {
    const m = manifestOf(dir);
    return [...new Set(["dependencies", "devDependencies", "optionalDependencies", "peerDependencies"].flatMap((k) => Object.keys(m?.[k] ?? {})))].filter((n) => n !== m.name && workspaceNames.has(n)).map((n) => workspaceNames.get(n));
  };
  const usesWorkspaceSibling = (dir) => siblingsOf(dir).length > 0;
  // The workspace packages a package's type check may open: the ones it declares, and theirs. The check's project
  // maps these and no other (bogusyogi/orthic#36): an import of a package that is not declared does not resolve,
  // so the row reads the folders named here and the gate can keep its pass until one of them changes.
  const siblingClosure = (dir) => {
    const seen = new Set();
    const todo = [dir];
    while (todo.length) for (const next of siblingsOf(todo.pop())) if (next !== dir && !seen.has(next)) { seen.add(next); todo.push(next); }
    return [...seen].sort();
  };
  for (const name of pkgNames) {
    const dir = npmDir(name);
    if (exists(path.join(liveRoot, dir, "tsconfig.json"))) {
      add(usesWorkspaceSibling(dir)
        ? { id: `tsc:${name}`, class: A, executes: true, tool: "pnpm", args: ["exec", "tsc", "--noEmit", "-p", TSC_PROJECT], tscWorkspace: siblingClosure(dir), env: PNPM_RUN_ENV, cwd: dir }
        : { id: `tsc:${name}`, class: A, executes: true, tool: "pnpm", args: ["exec", "tsc", "--noEmit", "-p", "tsconfig.json"], env: PNPM_RUN_ENV, cwd: dir });
    }
    if (hasConfig(dir, ESLINT_CONFIG_FILES)) add({ id: `eslint:${name}`, class: A, executes: true, tool: "pnpm", args: ["exec", "eslint", "."], env: PNPM_RUN_ENV, cwd: dir });
    if (hasConfig(dir, BIOME_CONFIG_FILES)) add({ id: `biome:${name}`, class: A, executes: true, tool: "pnpm", args: ["exec", "biome", "lint", "."], env: PNPM_RUN_ENV, cwd: dir });
    const oxlintDir = [...ancestorDirsOf(dir)].reverse().find((d) => OXLINT_CONFIG_FILES.some((f) => exists(path.join(liveRoot, inDir(d, f)))));
    if (oxlintDir !== undefined) {
      const configFile = OXLINT_CONFIG_FILES.find((f) => exists(path.join(liveRoot, inDir(oxlintDir, f))));
      let runsCode = configFile !== ".oxlintrc.json";
      if (!runsCode) { try { runsCode = /"jsPlugins"/.test(readFile(path.join(liveRoot, inDir(oxlintDir, configFile)))); } catch { runsCode = true; } }
      const configArgs = oxlintDir === dir ? [] : ["-c", path.posix.relative(dir, inDir(oxlintDir, configFile))];
      add({ id: `oxlint:${name}`, class: A, tool: "oxlint", args: [...configArgs, "."], root: "content", cwd: dir, ...(runsCode ? { executes: true } : {}) });
    }
  }
  const swiftFiles = files.filter((f) => f.startsWith("swift/") || f === "Package.swift" || f.endsWith("/Package.swift"));
  if (swiftFiles.length) {
    const packages = new Set();
    for (const f of swiftFiles) {
      const owner = ancestorDirsOf(path.posix.dirname(f)).reverse().find((d) => exists(path.join(contentRoot, inDir(d, "Package.swift"))));
      if (owner !== undefined) packages.add(owner);
      else notes.push(`${f}: no Package.swift at or above it, so no Swift package builds it`);
    }
    for (const dir of [...packages].sort()) {
      const id = dir === "" || dir === "." ? "swift-build" : `swift-build:${dir}`;
      const declared = swiftPackages?.[dir === "" ? "." : dir]?.qualifyOnly;
      const reason = typeof declared?.reason === "string" && declared.reason.trim() !== "" ? declared.reason.replace(/\s+/g, " ").trim() : null;
      if (declared && !reason) notes.push(`ci/gate.config.json swift.${dir}.qualifyOnly is ignored: it must be { "reason": "<why this package cannot build from the bare snapshot>" } with a non-empty reason; ${id} is planned`);
      if (!reason) {
        if (platform === "darwin") add({ id: dir === "" || dir === "." ? "swift-typecheck" : `swift-typecheck:${dir}`, class: B, tool: "swift", args: ["build", "--configuration", "release", "--disable-automatic-resolution"], root: "cargoLive", cwd: dir || ".", timeoutMs: 10 * 60_000, executes: true });
        else notes.push(`swift-typecheck skipped for ${dir === "" || dir === "." ? "the root package" : dir}: the Swift type-check runs on the Mac host only (platform ${platform})`);
      }
      if (reason) { qualifyOwed.push({ id, kind: "swift-build", dir: dir === "" ? "." : dir, reason }); notes.push(`${id} is not built by class B (ci/gate.config.json swift.${dir}.qualifyOnly: ${reason}); it is owed to the qualify stage`); }
      else if (platform === "darwin") add({ id, class: B, tool: "swift", args: ["build", "--configuration", "release", "--disable-automatic-resolution"], root: "cargoLive", ...(dir === "" || dir === "." ? {} : { cwd: dir }) });
      else notes.push(`swift files changed in ${dir === "" || dir === "." ? "the root package" : dir}; \`swift build\` is required on the Mac host before its push`);
    }
  }
  const lockOwners = new Map();
  for (const f of files) {
    if (!(f.startsWith("swift/") || /(^|\/)(Package\.swift|Package\.resolved)$/.test(f) || /(^|\/)[^/]+\.xcodeproj\//.test(f))) continue;
    const o = lockOwnerOf(f, { exists: (d) => exists(path.join(contentRoot, d)), ancestorDirs: ancestorDirsOf });
    if (o) lockOwners.set(`${o.kind}:${o.dir}`, o);
  }
  for (const o of [...lockOwners.values()].sort((a, b) => (a.dir < b.dir ? -1 : a.dir > b.dir ? 1 : 0))) {
    const resolved = o.kind === "xcode" ? `${o.dir}/project.xcworkspace/xcshareddata/swiftpm/Package.resolved` : inDir(o.dir, "Package.resolved");
    add({ id: o.dir === "." ? "swift-lock" : `swift-lock:${o.dir}`, class: A, internal: "swift-lock", lock: o, files: [o.kind === "xcode" ? `${o.dir}/project.pbxproj` : inDir(o.dir, "Package.swift"), resolved] });
  }
  const gradleRoots = new Set();
  for (const f of files) {
    if (!(GRADLE_BUILD_FILE.test(f) || /(^|\/)(gradle\.lockfile|libs\.versions\.toml)$/.test(f) || /(^|\/)gradle\/dependency-locks\//.test(f))) continue;
    const g = f.includes("/gradle/") && !GRADLE_BUILD_FILE.test(f) ? f.slice(0, f.indexOf("/gradle/") + 1) + "x" : f;
    const root = gradleOwnerOf(g, { exists: (d) => exists(path.join(contentRoot, d)), ancestorDirs: ancestorDirsOf });
    if (root !== null) gradleRoots.add(root);
  }
  for (const dir of [...gradleRoots].sort()) add({ id: dir === "." ? "gradle-lock" : `gradle-lock:${dir}`, class: A, internal: "gradle-lock", dir, files: [] });
  const pythonDirs = new Set();
  for (const f of files) if (PYTHON_LOCK_FILE.test(f)) pythonDirs.add(path.posix.dirname(f));
  for (const dir of [...pythonDirs].sort()) add({ id: dir === "." ? "python-lock" : `python-lock:${dir}`, class: A, internal: "python-lock", dir, files: [] });
  if (includeTests) {
    const deferredToCi = [];
    for (const name of crateNames) {
      if (outOfScope(name)) continue;
      const own = featuresOf(name);
      const sets = rustCratePlan(own, platform, crateOf(name)).baseSets;
      if (!sets.length) continue;
      const quiet = own.quietTests === true ? { quiet: true } : {};
      if (own.quietTests === true && quietTests === "ci") {
        deferredToCi.push(...sets.map((set, i) => rustScanId.testRust(name, sets.length, i)), ...(own.alsoSerial ? sets.map((set, i) => rustScanId.testRustSerial(name, sets.length, i)) : []));
        continue;
      }
      const e2e = e2eCrateDirs instanceof Set && e2eCrateDirs.has(rustDir(name));
      if (e2e) { qualifyOwed.push({ id: rustScanId.testRust(name, sets.length, 0), kind: "e2e-crate", dir: rustDir(name), crate: crateOf(name), reason: "end-to-end crate: its tests drive a built app and never run as class B unit tests (P7)" }); notes.push(`${crateOf(name)} is an end-to-end crate: its test scan compiles with --no-run here; its tests run in the qualify stage against the built app (qa.journeys), never as class B unit tests`); }
      sets.forEach((set, i) => {
        add({ id: rustScanId.testRust(name, sets.length, i), class: B, ...quiet, ...(cargoLiveRoot && quiet.quiet !== true ? { batchUnit: name } : {}), ...(e2e ? { e2e: true } : {}), ...(e2e ? e2eCompileIn(wsOf(name), "test", "-p", crateOf(name), ...set, "--locked", "--no-run") : cargoLiveRoot ? { ...cargoTestIn(wsOf(name), "test", "-p", crateOf(name), ...set, "--locked"), runOutside: { args: [] } } : cargoIn(wsOf(name), "test", "-p", crateOf(name), ...set, "--locked", "--no-fail-fast")) });
        if (own.alsoSerial) add({ id: rustScanId.testRustSerial(name, sets.length, i), class: B, ...quiet, ...(e2e ? { e2e: true, ...(cargoLiveRoot ? { reuseExecutables: rustScanId.testRust(name, sets.length, i) } : {}) } : {}), ...(e2e ? e2eCompileIn(wsOf(name), "test", "-p", crateOf(name), ...set, "--locked", "--no-run") : cargoLiveRoot ? { ...cargoTestIn(wsOf(name), "test", "-p", crateOf(name), ...set, "--locked"), runOutside: { args: ["--test-threads=1"] }, reuseExecutables: rustScanId.testRust(name, sets.length, i) } : cargoIn(wsOf(name), "test", "-p", crateOf(name), ...set, "--locked", "--no-fail-fast", "--", "--test-threads=1")) });
      });
    }
    for (const name of pkgNames) {
      let manifest = null;
      try { manifest = JSON.parse(readFile(path.join(liveRoot, npmDir(name), "package.json"))); } catch {  }
      if (!manifest?.scripts?.test) continue;
      const own = packageFeatures?.[name] ?? {};
      if (own.quietTests === true && quietTests === "ci") { deferredToCi.push(`test:npm:${name}`); continue; }
      const declared = declaredBrokerCall(name, own.requiresBroker);
      if (declared.problem) notes.push(declared.problem);
      const afterClassA = typeof own.afterClassA?.reason === "string" && own.afterClassA.reason.trim() !== "" ? own.afterClassA.reason.trim() : null;
      const brokerCall = scriptBrokerCall(manifest.scripts, "test") ?? declared.call ?? null;
      const buildCall = brokerCall ? null : scriptBuildCall(manifest.scripts, "test");
      const laterReason = brokerCall ? null : buildCall ? `its test script builds before testing (${buildCall.command}); it runs after class A, with the compile scans` : afterClassA ? `declared to run after class A (ci/gate.config.json npm.${name}.afterClassA): ${afterClassA}` : null;
      const isolatedCheckout = path.resolve(contentRoot) !== path.resolve(liveRoot);
      const classAEvidence = typeof own.classATests?.evidence === "string" && own.classATests.evidence.trim() !== "" ? own.classATests.evidence.trim() : null;
      const inClassA = classAEvidence && !brokerCall && !buildCall && !afterClassA;
      if (classAEvidence && !inClassA) notes.push(`npm.${name}.classATests is ignored: ${brokerCall ? "its test script reaches the broker" : buildCall ? `its test script builds (${buildCall.command})` : "it is declared afterClassA"}; it runs after class A`);
      let cargoTarget = null;
      if (targetDirs && cargoShim) {
        const reach = cargoReachOf({ unitDir: npmDir(name), scripts: manifest.scripts, declared });
        if (reach.unprovable && Object.keys(targetDirs).length) notes.push(`npm unit ${name}: the static walk cannot prove where its cargo writes (${reach.unprovable}); the runtime cargo wrapper binds each invocation to its workspace's checkout target directory or refuses it`);
      } else if (targetDirs) {
        const unitDir = npmDir(name);
        const scriptsOf = (dir) => { try { const m = JSON.parse(readFile(path.join(contentRoot, ...(dir === "." ? [] : dir.split("/")), "package.json"))); return m?.scripts && typeof m.scripts === "object" ? m.scripts : {}; } catch { return null; } };
        const packageDirOf = (pkg) => {
          for (const [unit, entry] of npmMap ?? []) {
            if (unit === pkg) return entry.dir;
            try { if (JSON.parse(readFile(path.join(contentRoot, ...(entry.dir === "." ? [] : entry.dir.split("/")), "package.json"))).name === pkg) return entry.dir; } catch {  }
          }
          return null;
        };
        const reach = cargoReachOf({ unitDir, scripts: manifest.scripts, declared, readScripts: scriptsOf, packageDirOf });
        const hasRust = Object.keys(targetDirs).length > 0;
        if (reach.unprovable) {
          if (hasRust) { refuse(`npm unit ${name}`, `its test reaches cargo while the compile reads a commit snapshot, and which workspace's outputs it writes cannot be proven (${reach.unprovable}); outputs must be the checkout's`, { npm: name }); continue; }
        } else if (reach.dir !== undefined || reach.dirs) {
          const workspaceOf = (from) => {
            let manifestDir = null;
            for (let d = from; ; d = path.posix.dirname(d) === "." || d === "." ? "." : path.posix.dirname(d)) {
              if (exists(path.join(contentRoot, ...(d === "." ? [] : d.split("/")), "Cargo.toml"))) { manifestDir = d; break; }
              if (d === ".") break;
            }
            const ws = manifestDir === null ? null : Object.hasOwn(targetDirs, manifestDir) ? manifestDir : ([...(rustMap?.values() ?? [])].find((u) => u.dir === manifestDir)?.cargoDir ?? null);
            return ws && targetDirs[ws] ? { ws } : { why: `its test reaches cargo from ${from}, ${manifestDir === null ? `which no Cargo.toml encloses` : `whose ${manifestDir}/Cargo.toml is not a known workspace or member`}; outputs must be the checkout's` };
          };
          const found = (reach.dirs ?? [reach.dir]).map(workspaceOf);
          const unknown = found.find((f) => f.why);
          if (unknown) { refuse(`npm unit ${name}`, unknown.why, { npm: name }); continue; }
          const workspaces = [...new Set(found.map((f) => f.ws))];
          if (workspaces.length > 1) { refuse(`npm unit ${name}`, `its test reaches cargo in more than one workspace (${workspaces.join(", ")} from ${reach.dirs.join(", ")}); one CARGO_TARGET_DIR binds the whole test, so one of them would write into another's outputs`, { npm: name }); continue; }
          cargoTarget = targetDirs[workspaces[0]];
        }
      }
      add({ id: `test:npm:${name}`, class: inClassA ? A : B, kind: "test", executes: true, classReason: inClassA ? `class A on recorded evidence (${classAEvidence}); run under the launch guard` : brokerCall ? "its test script reaches the broker (compiles); it runs with the compile scans" : laterReason ?? "test scripts execute project code and run after class A", ...(own.quietTests === true ? { quiet: true } : {}), ...(brokerCall ? { brokerCall } : {}), ...(testScriptIsChecksOnly(manifest.scripts) ? { checksOnly: true } : {}), tool: "pnpm", args: ["--dir", npmDir(name), "run", "test"], env: { ...PNPM_RUN_ENV, ...(isolatedCheckout ? { RIGHTKIT_ISOLATED_CHECKOUT: "1" } : {}), ...(cargoTarget ? { CARGO_TARGET_DIR: cargoTarget } : {}) } });
    }
    if (deferredToCi.length) notes.push(`${deferredToCi.length} quiet test scan(s) left to the CI shards (one crate per runner), not run here: ${deferredToCi.join(", ")}`);
  }

  const deferred = [];
  if (!localCompile) {
    scans = scans.map((x) => {
      if (x.tool !== "rustright" && !(x.tool === "cargo" && cargoCommand.length === 1)) return x;
      deferred.push(x.id);
      return { ...x, deferred: "no local compile grant; the broker refuses this scan" };
    });
    if (deferred.length) notes.push(`deferred, not passed (no local compile grant): ${deferred.join(", ")}`);
  }
  const batchNotes = new Map(); const groupCount = new Map();
  scans = scans.map((x) => {
    if (x.batchUnit === undefined) return x;
    const { batchUnit: unit, ...plain } = x;
    const isSidecarBound = sidecarBoundCrate({ dir: path.join(contentRoot, rustDir(unit)), exists, readFile }).bound;
    const taggedPlain = isSidecarBound ? { ...plain, sidecarBound: true } : plain;
    if (!classBBatching || x.deferred || !Array.isArray(x.args) || (x.tool !== "rustright" && x.tool !== "cargo")) return taggedPlain;
    const { at, crate, rest, target, keyRest, atKey } = batchKeyParts(x.args);
    let why = null;
    if (at < 0 || typeof crate !== "string" || x.args.indexOf("-p", at + 1) >= 0) why = "it does not name exactly one `-p <crate>`";
    else if (isSidecarBound && !isRustTestRowId(x.id) && x.publisherPhase !== "test") why = "sidecar-bound";
    const tripleKey = target ? target.replace(/-/g, "_") : null;
    const keyEnv = target ? Object.fromEntries(Object.entries(x.env ?? {}).filter(([k]) => !(k.endsWith(`_${tripleKey}`) || k.toUpperCase().endsWith(`_${tripleKey.toUpperCase()}`)))) : x.env;
    if (why) {
      batchNotes.set(why, (batchNotes.get(why) ?? 0) + 1);
      if (!target || at < 0 || typeof crate !== "string") return taggedPlain;
      const ownKey = sha256(canonicalJson({ tool: x.tool, cwd: x.cwd ?? ".", root: x.root, env: keyEnv, rest: keyRest, at: atKey, crate, only: "targets" })).slice(0, 16);
      groupCount.set(ownKey, (groupCount.get(ownKey) ?? 0) + 1);
      return { ...taggedPlain, batchable: { key: ownKey, at, crate, unit, target } };
    }
    const key = sha256(canonicalJson({ tool: x.tool, cwd: x.cwd ?? ".", root: x.root, env: keyEnv, rest: keyRest, at: atKey })).slice(0, 16);
    groupCount.set(key, (groupCount.get(key) ?? 0) + 1);
    return { ...taggedPlain, batchable: { key, at, crate, unit, ...(target ? { target } : {}) } };
  });
  if (preSidecarFastDiag) {
    scans = scans.filter((s) => s.class === A || (s.class === B && (laneOf(s) === "compile" || laneOf(s) === "doc") && !s.sidecarBound));
  }
  if (groupCount.size) {
    const grouped = [...groupCount.values()].filter((n) => n > 1);
    notes.push(`class B batching: ${scans.filter((x) => x.batchable).length} compile scan(s) in ${groupCount.size} configuration group(s); each group of one Cargo workspace runs as one cargo invocation naming every member (${grouped.reduce((a, n) => a + n, 0)} scan(s) in ${grouped.length} shared group(s)), a failed group is attributed per crate from cargo's JSON messages, every row keeps its own id and command; a group is never split by feature resolution (GATE-CONTRACT GC-A18, 2026-11-29)`);
    for (const [why, n] of batchNotes) notes.push(`class B batching: ${n} compile scan(s) stay their own invocation: ${why}`);
  }
  const ids = scans.map((s) => s.id);
  const dup = ids.find((id, i) => ids.indexOf(id) !== i);
  if (dup) throw new Error(`planScans: duplicate scan id ${dup}`);
  const classDigest = (cls) => digestScanSet(scans.filter((s) => s.class === cls));
  return {
    schema: SCAN_RESULT_SCHEMA, roots: { contentRoot, liveRoot, ...(cargoLiveRoot ? { cargoLiveRoot } : {}) }, changed: files, inputDigest, scans, notes, deferred, qualifyOwed,
    scanSetDigest: digestScanSet(scans), classDigests: { A: classDigest(A), B: classDigest(B) },
  };
}

const SAFE_SHIM_ARG = /^[A-Za-z0-9_.,:=@+\/\\-]+$/;
const SAFE_SHIM_PATH = /^[A-Za-z0-9_.,:=@+ \/\\()-]+$/;

export function resolveInvocation(command, args, { platform = process.platform, env = process.env, exists = fs.existsSync, execPath = process.execPath, readFile = (f) => fs.readFileSync(f, "utf8") } = {}) {
  if (platform !== "win32") return { file: command, args, verbatim: false };
  const hasExt = /\.[A-Za-z0-9]{1,4}$/.test(command);
  const pathKey = Object.keys(env).find((k) => k.toLowerCase() === "path");
  const dirs = /[\\/]/.test(command) ? [""] : String(env[pathKey] ?? "").split(";").filter(Boolean);
  const exts = String(env.PATHEXT || ".COM;.EXE;.BAT;.CMD").split(";").filter(Boolean).map((e) => e.toLowerCase());
  let found = null;
  for (const dir of dirs) {
    const base = dir ? path.win32.join(dir, command) : command;
    for (const ext of hasExt ? [""] : exts) if (!found && exists(base + ext)) found = base + ext;
  }
  if (!found) return { error: Object.assign(new Error(`spawn ${command} ENOENT`), { code: "ENOENT" }) };
  if (!/\.(cmd|bat)$/i.test(found)) return { file: found, args, verbatim: false };
  const cjs = path.win32.join(path.win32.dirname(found), "node_modules", "pnpm", "bin", "pnpm.cjs");
  if (/^pnpm\.cmd$/i.test(path.win32.basename(found)) && exists(cjs)) return { file: execPath, args: [cjs, ...args], verbatim: false };
  const entry = cmdShimEntry(found, { readFile, exists });
  if (entry) return { file: execPath, args: [entry, ...args], verbatim: false };
  const bad = args.find((a) => !SAFE_SHIM_ARG.test(a));
  if (bad !== undefined) return { error: new Error(`refusing to pass ${JSON.stringify(bad)} to the shell shim ${found}`) };
  if (!SAFE_SHIM_PATH.test(found)) return { error: new Error(`refusing to run shell shim ${found}: unsafe path`) };
  return { file: env.ComSpec || "cmd.exe", args: ["/d", "/s", "/c", `""${found}"${args.map((a) => ` ${a}`).join("")}"`], verbatim: true };
}

export function cmdShimEntry(shim, { readFile = (f) => fs.readFileSync(f, "utf8"), exists = fs.existsSync } = {}) {
  let text;
  try { text = String(readFile(shim)); } catch { return null; }
  const vars = new Map();
  for (const m of text.matchAll(/^\s*@?SET\s+"?([A-Za-z_][A-Za-z0-9_]*)=([^"\r\n]*)"?\s*$/gim)) vars.set(m[1].toUpperCase(), [...(vars.get(m[1].toUpperCase()) ?? []), m[2]]);
  const fromDp0 = (value) => {
    const m = /^%~dp0\\?(.+\.(?:mjs|cjs|js))$/i.exec(String(value ?? "").trim());
    if (!m) return null;
    const entry = path.win32.resolve(path.win32.dirname(shim), m[1]);
    return exists(entry) ? entry : null;
  };
  for (const line of text.split(/\r?\n/)) {
    if (!line.includes("%*")) continue;
    for (const q of line.matchAll(/"([^"]+)"/g)) {
      const token = q[1];
      const direct = fromDp0(token);
      if (direct) return direct;
      const v = /^%([A-Za-z_][A-Za-z0-9_]*)%$/.exec(token);
      if (v) for (const value of vars.get(v[1].toUpperCase()) ?? []) { const viaVar = fromDp0(value); if (viaVar) return viaVar; }
    }
  }
  return null;
}

export function defaultSpawn(command, args, options = {}) {
  if (isRememberedRead(command, args) && options.input === undefined && options.stdio === undefined) {
    const key = readMemoKey(command, args, options);
    if (READ_MEMO.has(key)) return { ...READ_MEMO.get(key) };
    const r = rawSpawn(command, args, options);
    if (r && !r.error && (r.status === 0 || (r.status === 128 && absentAtCommit(command, args ?? []) && /does not exist in|exists on disk, but not in/.test(String(r.stderr ?? ""))))) READ_MEMO.set(key, { status: r.status, signal: null, stdout: r.stdout, stderr: r.stderr });
    return r;
  }
  return rawSpawn(command, args, options);
}
function rawSpawn(command, args, options = {}) {
  if (options.boundedMs) return boundedSpawn(command, args, options);
  const inv = resolveInvocation(command, args, { env: options.env ?? process.env });
  if (inv.error) return { status: null, stdout: "", stderr: "", error: inv.error };
  return spawnSync(inv.file, inv.args, { encoding: "utf8", windowsHide: true, maxBuffer: 64 * 1024 * 1024, windowsVerbatimArguments: inv.verbatim, ...options, shell: false });
}

const READ_MEMO = new Map();
export function isRememberedRead(command, args) {
  const name = String(command).replaceAll("\\", "/").split("/").pop().replace(/\.(exe|cmd|bat)$/i, "").toLowerCase();
  const a = (args ?? []).map(String);
  if (a.length === 1 && ["--version", "-version", "-V", "version"].includes(a[0])) return true;
  if (name === "cargo-audit" && a.length === 2 && a[0] === "audit" && a[1] === "--version") return true;
  if (name === "pnpm") return (a.length === 2 && a[0] === "config" && a[1] === "list") || (a.length === 3 && a[0] === "config" && a[1] === "list" && a[2] === "--json") || (a.length === 3 && a[0] === "config" && a[1] === "get" && /^[a-z-]+$/i.test(a[2]));
  if (name !== "git") return false;
  let i = 0; while (i < a.length && (a[i] === "-c" || a[i] === "-C")) i += 2;
  const sub = a.slice(i);
  if (sub.length === 2 && sub[0] === "show" && /^[0-9a-f]{40}:.+/.test(sub[1])) return true;
  if (sub.length === 3 && sub[0] === "cat-file" && sub[1] === "-p" && /^[0-9a-f]{40}$/.test(sub[2])) return true;
  if (sub[0] === "ls-tree" && sub.length >= 2 && /^[0-9a-f]{40}$/.test(sub[sub.length - 1]) && sub.slice(1, -1).every((a) => /^-[a-z]$|^--name-only$|^--full-tree$/.test(a))) return true;
  return sub.length === 2 && sub[0] === "rev-parse" && sub[1] === "--show-toplevel";
}
export const PNPM_VERSION_ENV = /^(path|pnpm_home|corepack_.*|npm_config_.*|appdata|localappdata|userprofile|home|xdg_.*)$/i;
const readMemoKey = (command, args, options = {}) => {
  const a = (args ?? []).map(String); let i = 0; while (i < a.length && (a[i] === "-c" || a[i] === "-C")) i += 2;
  const sub = a.slice(i);
  if (/(^|[\\/])git(\.exe)?$/i.test(String(command)) && sub[0] !== "rev-parse") return sha256(JSON.stringify(["object", sub]));
  const tool = String(command).replaceAll("\\", "/").split("/").pop().replace(/.(exe|cmd|bat)$/i, "").toLowerCase();
  if (["actionlint", "shellcheck", "oxlint", "cargo-deny", "cargo-audit"].includes(tool) && (a.length === 1 || (a.length === 2 && a[1] === "--version"))) {
    let file = String(command); try { file = resolveInvocation(command, args, { env: options.env ?? process.env }).file ?? file; } catch {  }
    return sha256(JSON.stringify(["version", String(file).toLowerCase(), a]));
  }
  const versionOnly = tool === "pnpm" && a.length === 1 && a[0] === "--version";
  const keep = versionOnly ? (k) => PNPM_VERSION_ENV.test(k) : () => true;
  const env = options.env ? Object.keys(options.env).filter(keep).sort().map((k) => `${k}=${options.env[k]}`).join("\0") : "";
  return sha256(JSON.stringify([String(command), a, path.resolve(options.cwd ?? process.cwd()), env]));
};
export function rememberReads(spawn, { store = READ_MEMO } = {}) {
  return (command, args, options = {}) => {
    if (!isRememberedRead(command, args) || options.input !== undefined || options.stdio !== undefined) return spawn(command, args, options);
    const key = readMemoKey(command, args, options);
    if (store.has(key)) return { ...store.get(key) };
    const r = spawn(command, args, options);
    if (r && r.status === 0 && !r.error) store.set(key, { status: 0, signal: null, stdout: r.stdout, stderr: r.stderr });
    return r;
  };
}

const OUTPUT_KEEP = 4 * 1024 * 1024;
export function boundedSpawn(command, args, { boundedMs, backstopMs = boundedMs + 15000, cwd, env, pidFile = null } = {}) {
  const dir = pidFile ? null : fs.mkdtempSync(path.join(os.tmpdir(), "rk-probe-"));
  const pids = pidFile ?? path.join(dir, "pid");
  const script = `import(${JSON.stringify(new URL(import.meta.url).href)}).then(async (m) => {
    const [command, args, ms, pidFile] = JSON.parse(process.argv[1]); const fs = await import("node:fs");
    const ac = new AbortController(); const timer = setTimeout(() => ac.abort(), ms);
    const r = await m.defaultSpawnAsync(command, args, { signal: ac.signal, onSpawn: (pid) => fs.writeFileSync(pidFile, String(pid)) }); clearTimeout(timer);
    process.stdout.write(JSON.stringify({ status: r.status, stdout: r.stdout, stderr: r.stderr, timedOut: r.cancelled === true, error: r.cancelled ? null : (r.error ? { code: r.error.code ?? null, message: r.error.message } : null) }));
  });`;
  try {
    const r = spawnSync(process.execPath, ["--input-type=module", "-e", script, JSON.stringify([command, args, boundedMs, pids])], { cwd, env: env ?? process.env, encoding: "utf8", windowsHide: true, stdio: ["ignore", "pipe", "pipe"], timeout: backstopMs, killSignal: "SIGKILL", maxBuffer: 16 * 1024 * 1024 });
    const timeout = (why) => ({ status: null, stdout: "", stderr: "", timedOut: true, error: Object.assign(new Error(`timed out after ${boundedMs} ms${why}`), { code: "ETIMEDOUT" }) });
    if (r.error?.code === "ETIMEDOUT") {
      let pid = null; try { pid = Number(fs.readFileSync(pids, "utf8")) || null; } catch {  }
      if (pid) killProcessTree({ pid });
      return timeout(" (backstop)");
    }
    try {
      const o = JSON.parse(r.stdout);
      if (o.timedOut) return timeout("");
      return { status: o.status, stdout: o.stdout ?? "", stderr: o.stderr ?? "", ...(o.error ? { error: Object.assign(new Error(o.error.message), { code: o.error.code }) } : {}) };
    } catch { return { status: null, stdout: "", stderr: r.stderr ?? "", error: new Error(`the bounded probe gave no result (${r.error?.message ?? `exit ${r.status}`})`) }; }
  } finally { if (dir) fs.rmSync(dir, { recursive: true, force: true }); }
}

export function launchGuardEnv(env = process.env) {
  const current = String(env.NODE_OPTIONS ?? "");
  return { RIGHTKIT_CLASS_A_LAUNCH_GUARD: "1", NODE_OPTIONS: current.includes(LAUNCH_GUARD_IMPORT) ? current : `${current} ${LAUNCH_GUARD_IMPORT}`.trim() };
}

export function killProcessTree(child, { platform = process.platform, run = spawnSync, kill = (pid, sig) => process.kill(pid, sig) } = {}) {
  if (!child?.pid) return;
  if (platform === "win32") {
    try { run("taskkill", ["/T", "/F", "/PID", String(child.pid)], { windowsHide: true, stdio: "ignore" }); } catch {  }
    return;
  }
  try { kill(-child.pid, "SIGKILL"); } catch { try { child.kill("SIGKILL"); } catch {  } }
}

export function defaultSpawnAsync(command, args, options = {}) {
  if (isRememberedRead(command, args) && options.input === undefined && options.stdio === undefined && !options.stdoutFile && !options.onSpawn && !options.signal?.aborted) {
    const key = readMemoKey(command, args, options);
    if (READ_MEMO.has(key)) return Promise.resolve({ ...READ_MEMO.get(key) });
    return rawSpawnAsync(command, args, options).then((r) => { if (r && !r.error && (r.status === 0 || (r.status === 128 && absentAtCommit(command, args ?? []) && /does not exist in|exists on disk, but not in/.test(String(r.stderr ?? ""))))) READ_MEMO.set(key, { status: r.status, signal: null, stdout: r.stdout, stderr: r.stderr }); return r; });
  }
  return rawSpawnAsync(command, args, options);
}
function rawSpawnAsync(command, args, options = {}) {
  const { signal, stdoutFile, stdoutKeep = OUTPUT_KEEP, onSpawn, ...rest } = options;
  const inv = resolveInvocation(command, args, { env: rest.env ?? process.env });
  if (inv.error) return Promise.resolve({ status: null, stdout: "", stderr: "", error: inv.error });
  if (signal?.aborted) return Promise.resolve({ status: null, stdout: "", stderr: "", error: new Error("cancelled"), cancelled: true });
  return new Promise((resolve) => {
    let stdout = ""; let stderr = ""; let error = null;
    let truncated = false;
    const keep = (buf, chunk, limit) => { const next = buf + chunk; if (next.length > limit) { truncated = true; return next.slice(-limit); } return next; };
    let child;
    try {
      child = spawnChild(inv.file, inv.args, { windowsHide: true, windowsVerbatimArguments: inv.verbatim, stdio: ["ignore", "pipe", "pipe"], ...(signal && process.platform !== "win32" ? { detached: true } : {}), ...rest, shell: false, stdio: ["ignore", "pipe", "pipe"] });
    } catch (e) { resolve({ status: null, stdout: "", stderr: "", error: e }); return; }
    if (onSpawn && child.pid) onSpawn(child.pid);
    if (child.pid && process.platform !== "win32" && signal) { try { recordLockChild(child); } catch (e) { resolve({ status: null, stdout: "", stderr: "", error: e }); return; } }
    const onAbort = () => killProcessTree(child);
    signal?.addEventListener("abort", onAbort, { once: true });
    child.stdout.setEncoding("utf8"); child.stderr.setEncoding("utf8");
    const sink = stdoutFile ? fs.createWriteStream(stdoutFile) : null;
    if (sink) child.stdout.pipe(sink); else child.stdout.on("data", (c) => { stdout = keep(stdout, c, stdoutKeep); });
    child.stderr.on("data", (c) => { stderr = keep(stderr, c, OUTPUT_KEEP); });
    child.on("error", (e) => { error = e; });
    child.on("close", async (status) => {
      if (sink) await new Promise((done) => (sink.writableFinished ? done() : sink.on("finish", done).on("error", done)));
      signal?.removeEventListener("abort", onAbort);
      const cancelled = signal?.aborted === true;
      resolve({ status, stdout, stderr, ...(truncated ? { truncated: true } : {}), ...(error ? { error } : cancelled ? { error: new Error("cancelled") } : {}), ...(cancelled ? { cancelled: true } : {}) });
    });
    if (signal?.aborted) onAbort();
  });
}

export function stripTomlComments(text) {
  return String(text).split("\n").map((line) => {
    let quote = null;
    for (let i = 0; i < line.length; i += 1) {
      const ch = line[i];
      if (quote) { if (ch === "\\" && quote === '"') i += 1; else if (ch === quote) quote = null; }
      else if (ch === '"' || ch === "'") quote = ch;
      else if (ch === "#") return line.slice(0, i);
    }
    return line;
  }).join("\n");
}

export function testResultsProblem(results) {
  if (!results) return { code: "NO_TEST_SUMMARY", detail: "no test counts recorded" };
  if (results.runner === "checks") return null;
  if (["libtest", "node:test", "vitest"].includes(results.runner) && !(results.tests > 0) && !(results.fail > 0)) return null;
  if (!(results.tests > 0)) return { code: "NO_TESTS", detail: "the test scan executed no test" };
  if (results.fail > 0) return { code: "SUMMARY_FAILED", detail: `the test runner exited 0 but its summary reports ${results.fail} failed test(s)` };
  if (!(results.pass > 0)) return { code: "ALL_SKIPPED", detail: `the test scan passed no test: ${results.skipped ?? 0} skipped, ${results.todo ?? 0} todo of ${results.tests}` };
  return null;
}

// A package's `test` script that names no test runner anywhere in its command chain (repo checks: comment ratchet, protected keys, ...) is judged
// on its exit code. Any runner word, a *.test/*.spec file, or a script this cannot resolve counts as a runner, which must still print a summary.
const TEST_RUNNER_SEGMENT = /(?:^|[\s;&|(])(?:vitest|jest|mocha|ava|tap|playwright|cypress|karma|jasmine|uvu|rightkit-host-gate)(?=$|[\s;&|)])|\b(?:bun|deno|yarn|npm|pnpm)\s+(?:run\s+)?test\b|\bcargo\s+(?:nextest|test)\b|--test\b|\S\.(?:test|spec)\.[cm]?[jt]sx?\b/;
export function testScriptIsChecksOnly(scripts, name = "test", seen = new Set(), depth = 0) {
  const text = scripts?.[name];
  if (typeof text !== "string" || text.trim() === "" || seen.has(name) || depth > 4) return false;
  seen.add(name);
  for (const raw of text.split(/&&|\|\||;|\|/)) {
    const seg = raw.trim();
    if (!seg) continue;
    if (TEST_RUNNER_SEGMENT.test(seg)) return false;
    const via = /^(?:pnpm|npm|yarn)\s+(?:run\s+)?([\w:.-]+)\s*$/.exec(seg);
    if (via) { if (!testScriptIsChecksOnly(scripts, via[1], seen, depth + 1)) return false; continue; }
    if (/^(?:pnpm|npm|yarn)\b/.test(seg)) return false;
  }
  return true;
}

// Registry or DNS unreachable, or the registry answered with an error (a bad audit response, a 5xx): the tool never reached a verdict
// (SSOT item 16). A real finding (vulnerability table, severity, GHSA id) wins over a coincidental network word.
const NETWORK_DOWN = /ENOTFOUND|EAI_AGAIN|ECONNRESET|ECONNREFUSED|ETIMEDOUT|ESOCKETTIMEDOUT|EHOSTUNREACH|ENETUNREACH|No such host is known|getaddrinfo|socket hang up|network (?:is )?unreachable|UND_ERR_(?:CONNECT_TIMEOUT|SOCKET)|ERR_PNPM_AUDIT_BAD_RESPONSE|responded with 5\d\d/i;
const REAL_FINDING = /\d+\s+vulnerabilit(?:y|ies)\s+found|^\s*[│|]\s*(?:low|moderate|high|critical)\b|Severity:\s*(?:low|moderate|high|critical)|GHSA-[0-9a-z]{4}-[0-9a-z]{4}-[0-9a-z]{4}/im;
export function classifyNetworkUnavailable(text) {
  const t = String(text ?? "");
  if (REAL_FINDING.test(t)) return null;
  const hit = NETWORK_DOWN.exec(t);
  return hit ? { code: "NETWORK_UNAVAILABLE", detail: `the registry or DNS was unreachable or answered with an error (${hit[0]})` } : null;
}

export function parseTestSummary(text) {
  const lines = String(text ?? "").split(/\r?\n/);
  const node = { tests: 0, pass: 0, fail: 0, skipped: 0, todo: 0 }; let sawNode = false;
  for (const line of lines) {
    const m = /^[ℹ#]\s+(tests|pass|fail|skipped|todo)\s+(\d+)\s*$/.exec(line.trim());
    if (m) { node[m[1]] += Number(m[2]); sawNode = true; }
  }
  if (sawNode) return { runner: "node:test", ...node };
  const vt = lines.map((l) => l.replace(/\x1b\[[0-9;]*m/g, "")).reverse().find((l) => /^\s*Tests\s+.*\(\d+\)\s*$/.test(l));
  if (vt) {
    const n = (re) => Number((re.exec(vt) ?? [0, 0])[1]);
    const tests = Number(/\((\d+)\)\s*$/.exec(vt)[1]);
    return { runner: "vitest", tests, pass: n(/(\d+) passed/), fail: n(/(\d+) failed/), skipped: n(/(\d+) skipped/), todo: n(/(\d+) todo/) };
  }
  return null;
}

export function packageOfId(id) {
  const text = String(id ?? "");
  const old = /^([^\s#@]+) (\d[^\s]*) \(/.exec(text);
  if (old) return { name: old[1], version: old[2] };
  const hash = text.indexOf("#");
  if (hash === -1) return { name: null, version: null };
  const fragment = text.slice(hash + 1);
  const at = fragment.indexOf("@");
  if (at > 0) return { name: fragment.slice(0, at), version: fragment.slice(at + 1) || null };
  if (/^\d/.test(fragment)) {
    const segments = text.slice(0, hash).replace(/\/+$/, "").split("/");
    return { name: segments.at(-1) || null, version: fragment };
  }
  return { name: fragment || null, version: null };
}

export function parseTestListing(text) {
  const out = { binaries: [], buildFinished: null, artifacts: 0 };
  const seen = new Set();
  for (const raw of String(text ?? "").split(/\r?\n/)) {
    const line = raw.trimStart();
    if (!line.startsWith("{")) continue;
    let v; try { v = JSON.parse(line); } catch { continue; }
    if (v?.reason === "build-finished") out.buildFinished = (out.buildFinished ?? true) && v.success === true;
    else if (v?.reason === "compiler-artifact") {
      out.artifacts += 1;
      if (v.profile?.test !== true || typeof v.executable !== "string" || v.executable === "" || seen.has(v.executable)) continue;
      seen.add(v.executable);
      const pkg = packageOfId(v.package_id);
      const manifest = typeof v.manifest_path === "string" ? v.manifest_path : "";
      const target = typeof v.target?.name === "string" ? v.target.name : "";
      out.binaries.push({ package: pkg.name ?? target, version: pkg.version, target, kind: Array.isArray(v.target?.kind) ? v.target.kind.filter((k) => typeof k === "string") : [], executable: v.executable, manifestDir: manifest ? path.dirname(manifest) : "" });
    }
  }
  out.binaries.sort((a, b) => (a.executable < b.executable ? -1 : a.executable > b.executable ? 1 : 0));
  return out;
}

export function summarizeCargoJson(text) {
  const out = { records: 0, errors: {}, artifacts: {} };
  for (const raw of String(text ?? "").split(/\r?\n/)) {
    const line = raw.trimStart();
    if (!line.startsWith("{")) continue;
    let v; try { v = JSON.parse(line); } catch { continue; }
    if (!v || typeof v.reason !== "string") continue;
    out.records += 1;
    const name = packageOfId(v.package_id).name;
    if (!name) continue;
    if (v.reason === "compiler-message") {
      const level = String(v.message?.level ?? "");
      if (level !== "error" && !level.startsWith("error: internal")) continue;
      const e = (out.errors[name] ??= { count: 0, rendered: [] });
      e.count += 1;
      if (e.rendered.length < 4 && typeof v.message?.rendered === "string") e.rendered.push(v.message.rendered.trimEnd().slice(0, 700));
    } else if (v.reason === "compiler-artifact") {
      if ((Array.isArray(v.target?.kind) ? v.target.kind : []).includes("custom-build")) continue;
      out.artifacts[name] = (out.artifacts[name] ?? 0) + 1;
    }
  }
  return out;
}

export function docVerdicts(summary, units, crates) {
  if (!summary || !(summary.records > 0) || !Array.isArray(units) || units.length !== crates.length) return null;
  if (!crates.some((c) => summary.artifacts?.[c] > 0)) return null;
  return units.map((unit, k) => {
    const err = summary.errors?.[crates[k]];
    if (err?.count) return { unit, fail: true, detail: `${err.count} error(s) in ${crates[k]}: ${err.rendered.join(" | ")}` };
    if (!(summary.artifacts?.[crates[k]] > 0)) return { unit, fail: true, detail: `no documentation artifact for ${crates[k]}: it did not build (a dependency or build script failed before it; see the invocation's output)` };
    return { unit, fail: false, detail: "" };
  });
}

export function listingFailureText(text, limit = 8000) {
  const out = [];
  for (const raw of String(text ?? "").split(/\r?\n/)) {
    const line = raw.trimEnd();
    if (!line.trim()) continue;
    if (!line.trimStart().startsWith("{")) { out.push(line); continue; }
    try { const v = JSON.parse(line); if (v?.reason === "compiler-message" && v.message?.level === "error" && typeof v.message.rendered === "string") out.push(v.message.rendered.trimEnd()); } catch { out.push(line.slice(0, 300)); }
  }
  return out.join("\n").slice(-limit);
}

export function parseLibtestSummary(text) {
  const sum = { results: 0, ok: true, passed: 0, failed: 0, ignored: 0, measured: 0, filteredOut: 0 };
  for (const line of String(text ?? "").split(/\r?\n/)) {
    const m = /^test result: (ok|FAILED)\. (.*)$/.exec(line.trimEnd());
    if (!m) continue;
    const counts = {}; for (const c of m[2].matchAll(/(\d+) (passed|failed|ignored|measured|filtered out)/g)) counts[c[2]] = Number(c[1]);
    if (counts.passed === undefined || counts.failed === undefined) continue;
    sum.results += 1; sum.ok = sum.ok && m[1] === "ok";
    sum.passed += counts.passed; sum.failed += counts.failed; sum.ignored += counts.ignored ?? 0; sum.measured += counts.measured ?? 0; sum.filteredOut += counts["filtered out"] ?? 0;
  }
  return sum.results > 0 ? sum : null;
}

const TEST_RUN_OPS = Object.freeze({
  realpath: (p) => fs.realpathSync.native(p),
  isFile: (p) => fs.statSync(p).isFile(),
  isDir: (p) => fs.statSync(p).isDirectory(),
  digestFile: (p) => sha256(fs.readFileSync(p)),
});

const insideDir = (real, dirReal, platform) => {
  const mod = platform === "win32" ? path.win32 : path;
  const fold = (p) => (platform === "win32" ? p.toLowerCase() : p);
  const rel = mod.relative(fold(dirReal), fold(real));
  return rel !== "" && !mod.isAbsolute(rel) && rel.split(/[\\/]/)[0] !== "..";
};

const GENERATION_LEAVES = Object.freeze(["target", "t"]);
const isGenerationLeaf = (segment) => GENERATION_LEAVES.includes(segment);
export function isInsideGenerationTarget(dir, outputRoots, platform = process.platform) {
  const mod = platform === "win32" ? path.win32 : path;
  for (const root of outputRoots) {
    const rel = mod.relative(platform === "win32" ? mod.resolve(root).toLowerCase() : mod.resolve(root), platform === "win32" ? mod.resolve(dir).toLowerCase() : mod.resolve(dir));
    const segments = rel.split(/[\\/]/);
    if (segments.length >= 4 && segments[0] !== ".." && !mod.isAbsolute(rel) && /^[0-9a-f]{12}$/.test(segments[0]) && segments[1] === "g" && /^[0-9]{3,}$/.test(segments[2]) && isGenerationLeaf(segments[3])) return true;
  }
  return false;
}
export function containTestExecutables(binaries, { boundDirs, generationRoots = null, platform = process.platform, ops = TEST_RUN_OPS } = {}) {
  const mod = platform === "win32" ? path.win32 : path;
  const problems = []; const accepted = [];
  const dirs = [];
  for (const d of boundDirs ?? []) { try { dirs.push(ops.realpath(d)); } catch {  } }
  if (dirs.length === 0) return { accepted, problems: [`no verified output directory exists (${(boundDirs ?? []).join(", ") || "none bound"}); no test executable can be shown to come from the compile`] };
  for (const b of binaries) {
    const exe = b.executable;
    if (!mod.isAbsolute(exe)) { problems.push(`${exe} is not an absolute path`); continue; }
    if (generationRoots && !isInsideGenerationTarget(mod.dirname(exe), generationRoots, platform)) { problems.push(`${exe} is not inside a managed generation target`); continue; }
    let real;
    try { real = ops.realpath(exe); if (!ops.isFile(real)) throw new Error("not a regular file"); } catch (e) { problems.push(`${exe} is not a readable file (${e.message})`); continue; }
    if (!dirs.some((d) => insideDir(real, d, platform))) { problems.push(`${exe} resolves to ${real}, outside the verified output directory ${dirs.join(", ")}`); continue; }
    let sha = null; try { sha = ops.digestFile(real); } catch (e) { problems.push(`${exe} cannot be read (${e.message})`); continue; }
    accepted.push({ ...b, real, sha256: sha });
  }
  return { accepted, problems };
}

export function signedTestExecutableProblems(accepted, signed, reason = null, platform = process.platform) {
  if (!Array.isArray(signed)) return [`the broker signed no test executable list (${reason ?? "none given"})`];
  const norm = (p) => { const r = (platform === "win32" ? path.win32 : path.posix).normalize(String(p)); return platform === "win32" ? r.toLowerCase() : r; };
  const byPath = new Map(signed.map((e) => [norm(e?.path), e]));
  const problems = [];
  for (const b of accepted) {
    const e = byPath.get(norm(b.executable)) ?? byPath.get(norm(b.real));
    if (!e) problems.push(`${b.executable} is not in the broker's signed test executables`);
    else if (e.sha256 !== b.sha256) problems.push(`${b.executable} has sha256 ${b.sha256}, the broker signed ${e.sha256}`);
  }
  return problems;
}

export function testRunConcurrency({ cpus = os.cpus().length } = {}) {
  return Math.max(1, Math.floor((cpus * 0.8) / 3));
}
export const hostCpuCap = ({ cpus = os.cpus().length, apps = 3, cap = 0.8 } = {}) => Math.max(1, Math.floor((cpus * cap) / apps));

export async function runTestBinaries({ scan, binaries, spawn, env, limitMs, signal = null, ops = TEST_RUN_OPS, concurrency = testRunConcurrency() }) {
  const args = [...(scan.runOutside?.args ?? [])];
  const ctl = new AbortController();
  const startedAt = Date.now();
  const clock = setTimeout(() => ctl.abort(), limitMs);
  const runSignal = signal ? AbortSignal.any([signal, ctl.signal]) : ctl.signal;
  const executables = []; const failures = []; const total = { tests: 0, pass: 0, fail: 0, skipped: 0, todo: 0 };
  let stopped = null;
  const slots = new Array(binaries.length);
  const outputs = new Array(binaries.length);
  const runOne = async (b, index) => {
    const executables = { push: (e) => { slots[index] = e; } };
    {
      const label = `${b.package}::${b.target}`;
      if (runSignal.aborted) { stopped = signal?.aborted ? "CANCELLED" : "TIMEOUT"; executables.push({ label, sha256: b.sha256, status: "not-run" }); return; }
      try { if (!b.manifestDir || !ops.isDir(b.manifestDir)) { failures.push(`${label}: its package directory ${b.manifestDir || "(none)"} does not exist`); executables.push({ label, sha256: b.sha256, status: "fail" }); return; } } catch (e) { failures.push(`${label}: its package directory ${b.manifestDir} is unreadable (${e.message})`); executables.push({ label, sha256: b.sha256, status: "fail" }); return; }
      const childEnv = { ...env, CARGO_MANIFEST_DIR: b.manifestDir, CARGO_PKG_NAME: b.package, ...(b.version ? { CARGO_PKG_VERSION: b.version } : {}) };
      const remaining = Math.max(1, limitMs - (Date.now() - startedAt));
      let r;
      try { r = await spawn(b.real, args, { cwd: b.manifestDir, env: childEnv, signal: runSignal, boundedMs: remaining }); } catch (e) { r = { error: e }; }
      if (runSignal.aborted && (!r || r.error || r.status !== 0)) { stopped = signal?.aborted ? "CANCELLED" : "TIMEOUT"; executables.push({ label, sha256: b.sha256, status: "not-run" }); return; }
      if (r?.error?.code === "ETIMEDOUT" || r?.timedOut === true) { stopped = "TIMEOUT"; executables.push({ label, sha256: b.sha256, status: "fail" }); failures.push(`${label}: killed with its process tree at the run limit`); return; }
      outputs[index] = { label, exit: r?.status ?? null, signal: r?.signal ?? null, stdout: String(r?.stdout ?? ""), stderr: String(r?.stderr ?? "") };
      const summary = parseLibtestSummary(`${r?.stdout ?? ""}\n${r?.stderr ?? ""}`);
      if (summary) { total.tests += summary.passed + summary.failed + summary.ignored; total.pass += summary.passed; total.fail += summary.failed; total.skipped += summary.ignored; }
      const output = `${r?.stdout ?? ""}\n${r?.stderr ?? ""}`.replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, "");
      const skipMarkers = output.split(/\r\n|\n|\r/).filter((line) => /(?:^|[\s\]:])SKIP(?=[\s:]|$)/.test(line)).length;
      const entry = { label, sha256: b.sha256, outputTruncated: r?.truncated === true, skipMarkers, status: "pass", ...(summary ? { passed: summary.passed, failed: summary.failed, ignored: summary.ignored } : {}) };
      if (!r || r.error) { entry.status = "fail"; failures.push(`${label}: ${r?.error?.message ?? "no result"}`); }
      else if (r.status !== 0) { entry.status = "fail"; failures.push(`${label}: ${failureDetail(r) || `exit ${r.status}`}`); }
      else if (summary && (!summary.ok || summary.failed > 0)) { entry.status = "fail"; failures.push(`${label}: exited 0 but its summary reports ${summary.failed} failed test(s)`); }
      executables.push(entry);
    }
  };
  try {
    let next = 0;
    const worker = async () => { while (next < binaries.length) { const i = next; next += 1; await runOne(binaries[i], i); } };
    await Promise.all(Array.from({ length: Math.max(1, Math.min(concurrency, binaries.length)) }, () => worker()));
    for (const e of slots) if (e) executables.push(e);
  } finally { clearTimeout(clock); }
  const results = { runner: "libtest", ...total, binaries: executables.length };
  if (stopped === "CANCELLED") return { status: "not-run", code: "CANCELLED", detail: "cancelled while running", results, executables, outputs: outputs.filter(Boolean) };
  if (stopped === "TIMEOUT") return { status: "fail", code: "TIMEOUT", detail: `${scan.id}: its test executables ran longer than the ${Math.round(limitMs / 1000)} s run limit and were killed with their process tree${failures.length ? `; ${failures.slice(0, 3).join(" | ")}` : ""}`, results, executables, outputs: outputs.filter(Boolean) };
  if (failures.length) return { status: "fail", code: "TEST_FAILED", detail: `${failures.length} of ${executables.length} test executable(s) failed: ${failures.slice(0, 5).join(" | ")}`.slice(0, 4000), results, executables, outputs: outputs.filter(Boolean) };
  const problem = testResultsProblem(results);
  if (problem) return { status: "fail", code: problem.code, detail: `${problem.detail} (summed over ${executables.length} test executable(s) of ${scan.id})`, results, executables, outputs: outputs.filter(Boolean) };
  return { status: "pass", results, executables, outputs: outputs.filter(Boolean) };
}

export const RUN_SCRIPT_LIMIT_BYTES = 3800;
export function runScriptLimitProblem(scan, ctx) {
  if (!scan?.runScriptLimit) return null;
  const { files, bytes } = scan.runScriptLimit;
  const over = files.flatMap((file) => { try { return oversizedRunScripts(ctx.read(file), file, bytes); } catch { return [`${file}: unreadable`]; } });
  return over.length ? `run: scripts over ${bytes} bytes (actionlint 1.7.12 deadlocks on them, rhysd/actionlint#702; split the step): ${over.join("; ")}` : null;
}
export function oversizedRunScripts(text, file, limit = RUN_SCRIPT_LIMIT_BYTES) {
  const lines = String(text).split(/\r?\n/);
  const out = [];
  for (let i = 0; i < lines.length; i += 1) {
    const m = /^(\s*)(?:-\s+)?run:\s*[|>][-+0-9]*\s*$/.exec(lines[i]);
    if (!m) continue;
    const keyIndent = lines[i].indexOf("run:");
    const body = [];
    let j = i + 1;
    for (; j < lines.length; j += 1) {
      const line = lines[j];
      if (line.trim() === "") { body.push(""); continue; }
      if (line.length - line.trimStart().length <= keyIndent) break;
      body.push(line);
    }
    while (body.length && body[body.length - 1] === "") body.pop();
    const indent = Math.min(...body.filter(Boolean).map((l) => l.length - l.trimStart().length));
    const script = body.map((l) => l.slice(Number.isFinite(indent) ? indent : 0)).join("\n") + "\n";
    const bytes = Buffer.byteLength(script);
    if (bytes > limit) out.push(`${file}:${i + 1} ${bytes} bytes`);
    i = j - 1;
  }
  return out;
}

export const QUIET_LEASE_MAX_MS = 30 * 60_000;
export const QUIET_SCAN_MAX_MS = 26 * 60_000;
export const PROBE_TIMEOUT_MS = 60_000;
export function scanTimeoutMs(scan, options = {}) {
  if (Number.isFinite(scan?.timeoutMs) && scan.timeoutMs > 0) return scan.timeoutMs;
  if (Number.isFinite(options.scanTimeoutMs) && options.scanTimeoutMs > 0) return options.scanTimeoutMs;
  if (scan?.tool === "actionlint") return 5 * 60_000;
  return scan?.class === SCAN_CLASS.B ? 60 * 60_000 : 30 * 60_000;
}

export function isBrokerCarriedScan(scan, { brokerHost = false, seam = false } = {}) {
  if (brokerHost !== true && !seam) return false;
  if (scan?.tool === "rustright" || scan?.tool === "cargo") return true;
  if (scan?.tool === "swift") return Boolean(seam);
  return Boolean(scan?.brokerCall);
}

export const LOCAL_CLASS_B_JOBS = 3;
export function isBrokerScheduledScan(scan, ctx) {
  return isBrokerCarriedScan(scan, ctx) && (scan?.tool === "rustright" || scan?.tool === "cargo" || scan?.tool === "swift");
}

function scanDirectory(scan) {
  if (typeof scan?.cwd === "string") return scan.cwd;
  const at = Array.isArray(scan?.args) ? scan.args.indexOf("--dir") : -1;
  return at >= 0 && typeof scan.args[at + 1] === "string" ? scan.args[at + 1] : null;
}
export function classBChainKey(scan, carried) {
  const dir = scanDirectory(scan);
  if (carried && typeof scan?.executionWorkspace === "string") return scan.executionWorkspace;
  return carried ? (dir ?? ".") : `local:${dir ?? scan?.id ?? "."}`;
}

export async function scheduleBrokerHostClassB({ scans, lanes, carried, localJobs, run, pipeline = 1, stopBeforeTests = null, onAllStarted = null, startedGraceMs = 1000 }) {
  const chains = new Map();
  const fastDiagRow = new Set([...(lanes.compile ?? []), ...(lanes.doc ?? [])]);
  for (const lane of ["compile", "doc", "tests"]) {
    for (const i of lanes[lane] ?? []) { const key = classBChainKey(scans[i], carried(scans[i])); if (!chains.has(key)) chains.set(key, []); chains.get(key).push(i); }
  }
  const limit = Math.max(1, Number(localJobs) || 1);
  let held = 0; const waiters = [];
  const take = async () => { while (held >= limit) await new Promise((resolve) => waiters.push(resolve)); held += 1; };
  const free = () => { held -= 1; waiters.shift()?.(); };
  const depth = Math.max(1, Number(pipeline) || 1);
  // A chain's tests are submitted behind its clippy and doc rows, not after their receipts: the broker queues them on
  // the workspace and starts the next the moment the last ends (AA05). A test row not yet submitted when a fast row
  // has failed is skipped; one already queued runs.
  const gatedRun = typeof stopBeforeTests === "function" ? (i) => (fastDiagRow.has(i) || !stopBeforeTests() ? run(i) : undefined) : run;
  // AA04: `onAllStarted` is told once, `startedGraceMs` after the last row of the pass started (its seam client has submitted
  // by then; the send happens in that child, which reports no submit event) or as soon as every row has settled, whichever is
  // first. Work parked behind this pass (the sidecar warm-up at its start barrier) is then sent while the pass's last broker
  // job still runs, never before it and never after the pass has returned.
  const total = [...chains.values()].reduce((n, chain) => n + chain.length, 0);
  let started = 0; let settled = 0; let told = false; let timer = null;
  const tell = () => { if (told || typeof onAllStarted !== "function") return; told = true; if (timer) clearTimeout(timer); try { onAllStarted(); } catch {  } };
  const gated = (i) => {
    const r = Promise.resolve(gatedRun(i));
    started += 1;
    if (started >= total && !told) { timer = setTimeout(tell, Math.max(0, Number(startedGraceMs) || 0)); timer.unref?.(); }
    return r.finally(() => { settled += 1; if (settled >= total) tell(); });
  };
  if (total === 0) tell();
  const runGated = async (chain) => {
    const flight = new Set();
    for (const i of chain) {
      const local = !carried(scans[i]);
      if (local) {
        await Promise.all(flight);
        await take();
        try { await gated(i); } finally { free(); }
        continue;
      }
      while (flight.size >= depth) await Promise.race(flight);
      const job = Promise.resolve(gated(i)).finally(() => flight.delete(job));
      flight.add(job);
    }
    await Promise.all(flight);
  };
  await Promise.all([...chains.values()].map((chain) => runGated(chain)));
  tell();
}

export function laneOf(scan) {
  if (scan.publisherPhase === "compile" || scan.tool === "swift") return "compile";
  if (/^(clippy|check|check-features|check-dependent):/.test(scan.id)) return "compile";
  if (/^doc:/.test(scan.id)) return "doc";
  return scan.quiet === true ? "quiet" : "tests";
}

const FAILURE_LINE = /(^|[\s\[])(FAILED|panicked at|error(\[E\d+\])?:|error\[|^failures:|ERR_PNPM_\w+|Error:|assertion `?left|^thread '.*' panicked)|^\[ERROR\]|^\w+Error:|error \(E[A-Z]+\)/;
export function failureDetail(r) {
  const lines = (text) => String(text ?? "").split(/\r?\n/).map((l) => l.trimEnd()).filter((l) => l.trim());
  const out = lines(r?.stdout); const err = lines(r?.stderr);
  const hits = [...out, ...err].filter((l) => FAILURE_LINE.test(l));
  const quoted = (l) => /^\s*(warning:|\|)/.test(l) || /warning: linker std(err|out)/.test(l);
  const named = [...hits.filter((l) => !quoted(l)), ...hits.filter(quoted)].slice(0, 12);
  const ends = [...out.slice(-4), ...err.slice(-4)];
  const missing = [...out, ...err].map((l) => l.match(/^error: no such command: `(audit|deny)`/)?.[1]).find(Boolean);
  const lead = missing ? [`required tool cargo-${missing} is missing or not runnable (cargo has no \`${missing}\` subcommand); a required scan is never skipped`] : [];
  return [...new Set([...lead, ...auditVulnerabilities(r?.stdout), ...named, ...ends])].join(" | ");
}
function swiftDiagnosticProblems(r, dir) {
    const output = `${r?.stdout ?? ""}\n${r?.stderr ?? ""}`.replace(/\x1b\[[0-9;]*m/g, "");
    const diagnostics = [...new Set(output.split(/\r?\n/).filter((l) => /\.swift:\d+:\d+: error:/.test(l)).map((l) => l.trim().replace(/^.*?(?=[^/\\\s]+\.swift:\d+:\d+: error:)/, "")))];
    if (diagnostics.length) return diagnostics.slice(0, 8).map((d) => `${dir === "." ? "" : `${dir}: `}${d}`);
    return [`${dir === "." ? "swift package" : dir}: the Swift type-check did not complete (exit ${r?.status ?? "none"}) and printed no Swift diagnostic: ${failureDetail(r)}`];
}
function auditVulnerabilities(text) {
  const out = [];
  for (const block of String(text ?? "").split(/\r?\n[ \t]*\r?\n/)) {
    const m = block.match(/^Crate:[ \t]+(\S+)[ \t]*\r?\nVersion:[ \t]+(\S+)/m);
    if (!m || /^Warning:/m.test(block)) continue;
    const id = block.match(/^ID:[ \t]+(\S+)/m)?.[1];
    out.push(`vulnerable: ${m[1]} ${m[2]}${id ? ` ${id}` : ""}`);
  }
  return out.slice(0, 6);
}
const tail = failureDetail;

export function findRustfmt({ env = process.env, exists = fs.existsSync, readdir = fs.readdirSync, platform = process.platform, home = os.homedir(), spawn = defaultSpawn } = {}) {
  if (env.RUSTFMT && exists(env.RUSTFMT)) return env.RUSTFMT;
  const exe = platform === "win32" ? "rustfmt.exe" : "rustfmt";
  const toolchains = path.join(env.RUSTUP_HOME || path.join(home, ".rustup"), "toolchains");
  if (exists(toolchains)) {
    const found = readdir(toolchains)
      .map((d) => ({ d, v: (d.match(/^(\d+)\.(\d+)(?:\.(\d+))?-/) || []).slice(1).map((n) => Number(n || 0)) }))
      .filter((t) => t.v.length && exists(path.join(toolchains, t.d, "bin", exe)))
      .sort((a, b) => b.v[0] - a.v[0] || b.v[1] - a.v[1] || b.v[2] - a.v[2]);
    if (found.length) return path.join(toolchains, found[0].d, "bin", exe);
  }
  const which = spawn(platform === "win32" ? "where" : "which", [exe]);
  if (typeof which?.then === "function") throw new TypeError("findRustfmt needs a synchronous spawn");
  return which && which.status === 0 ? String(which.stdout).split(/\r?\n/)[0].trim() : null;
}

async function defaultLoadToml() {
  const mod = await import("smol-toml");
  return mod.parse;
}
const TRUSTED_YAML_PARSER = fileURLToPath(new URL("./workflow-yaml.mjs", import.meta.url));
async function defaultLoadYaml() {
  if (!fs.existsSync(TRUSTED_YAML_PARSER)) throw new Error(`strict YAML parser not found at ${TRUSTED_YAML_PARSER}`);
  return (await import(pathToFileURL(TRUSTED_YAML_PARSER).href)).parseYaml;
}
async function defaultScanSecrets() {
  return (await import("./secret-scan.mjs")).scanCrateForSecrets;
}

export async function ignoredPathSkipSpec(ctx) {
  const git = async (args) => { try { return await ctx.deps.spawn("git", args, { cwd: ctx.contentRoot, encoding: "utf8", env: ctx.deps.env }); } catch { return null; } };
  const top = Array.isArray(ctx.trackedFiles) ? null : await git(["rev-parse", "--show-toplevel"]);
  const same = (a, b) => { try { return fs.realpathSync(a) === fs.realpathSync(b); } catch { return path.resolve(a) === path.resolve(b); } };
  if (!top || top.status !== 0 || !same(String(top.stdout ?? "").trim(), ctx.contentRoot)) {
    if (!Array.isArray(ctx.trackedFiles)) return null;
    return { kind: "tracked", base: ctx.contentRoot, tracked: [...ctx.trackedFiles] };
  }
  const listed = await git(["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"]);
  if (!listed || listed.status !== 0) return null;
  const entries = String(listed.stdout ?? "").split("\0").filter(Boolean);
  return { kind: "ignored", root: ctx.contentRoot, dirs: entries.filter((e) => e.endsWith("/")), files: entries.filter((e) => !e.endsWith("/")) };
}

export async function ignoredPathSkip(ctx) {
  return skipFromSpec(await ignoredPathSkipSpec(ctx));
}

export function cargoEditions(text) {
  const out = { pkg: undefined, ws: undefined, pkgBad: undefined, wsBad: undefined, isWorkspace: false };
  let table = "";
  for (const raw of String(text).split(/\r?\n/)) {
    const header = /^\s*\[\[?([^\]]+)\]\]?\s*(?:#.*)?$/.exec(raw);
    if (header) {
      table = header[1].trim();
      if (table === "workspace" || table.startsWith("workspace.")) out.isWorkspace = true;
      continue;
    }
    if (table !== "" && table !== "package" && table !== "workspace.package") continue;
    const line = raw.replace(/^(\s*)(["'])edition\2/, "$1edition");
    if (!/^\s*edition\s*(?:[.=]|$)/.test(line)) continue;
    let value;
    if (/^\s*edition\.workspace\s*=\s*true\s*(?:#.*)?$/.test(line) || /^\s*edition\s*=\s*\{\s*workspace\s*=\s*true\s*\}\s*(?:#.*)?$/.test(line)) value = "workspace";
    else value = (/^\s*edition\s*=\s*(?:"(\d{4})"|'(\d{4})')\s*(?:#.*)?$/.exec(line) || []).slice(1).find(Boolean);
    if (table === "workspace.package") {
      if (value !== undefined && value !== "workspace") out.ws = value; else out.wsBad = raw.trim();
    } else if (value !== undefined) out.pkg = value;
    else out.pkgBad = raw.trim();
  }
  return out;
}

function rustEditionResolver({ contentRoot, exists, readFile }) {
  const root = path.normalize(contentRoot);
  const inside = (dir) => { const rel = path.relative(root, dir); return rel === "" || !(rel === ".." || rel.startsWith(`..${path.sep}`) || path.isAbsolute(rel)); };
  const rel = (dir) => posix(path.relative(root, path.join(dir, "Cargo.toml")));
  const parsed = new Map();
  const manifestAt = (dir) => {
    if (!parsed.has(dir)) {
      let value;
      try { value = cargoEditions(readFile(path.join(dir, "Cargo.toml"))); } catch (e) { value = { unreadable: String(e?.message ?? e).split("\n")[0] }; }
      parsed.set(dir, value);
    }
    return parsed.get(dir);
  };
  const ancestors = function* (start) {
    for (let dir = start; inside(dir); dir = path.dirname(dir)) {
      yield dir;
      if (path.dirname(dir) === dir) return;
    }
  };
  return (file) => {
    const dir = [...ancestors(path.dirname(path.join(root, file)))].find((d) => exists(path.join(d, "Cargo.toml")));
    if (dir === undefined) return { edition: "2021" };
    const manifest = rel(dir);
    const info = manifestAt(dir);
    if (info.unreadable) return { manifest, problem: `${manifest} cannot be read (${info.unreadable}), so its edition is unknown` };
    if (info.pkgBad !== undefined) return { manifest, problem: `${manifest} has an edition entry the scan cannot read (${info.pkgBad}); write edition = "NNNN" or edition.workspace = true` };
    if (info.pkg === undefined) return { edition: info.ws ?? "2021" };
    if (info.pkg !== "workspace") return { edition: info.pkg };
    const inherits = `${manifest} sets edition.workspace = true`;
    for (const up of ancestors(dir)) {
      if (!exists(path.join(up, "Cargo.toml"))) continue;
      const w = manifestAt(up);
      if (w.unreadable) return { manifest, problem: `${inherits}, but ${rel(up)} cannot be read (${w.unreadable}), so its edition is unknown` };
      if (!w.isWorkspace) continue;
      if (w.wsBad !== undefined) return { manifest, problem: `${inherits}, but its workspace root ${rel(up)} has a [workspace.package] edition entry the scan cannot read (${w.wsBad})` };
      if (w.ws === undefined) return { manifest, problem: `${inherits}, but its workspace root ${rel(up)} declares no literal [workspace.package] edition = "NNNN" to inherit` };
      return { edition: w.ws };
    }
    return { manifest, problem: `${inherits}, but no Cargo.toml at or above it declares a [workspace], so there is no [workspace.package] edition to inherit` };
  };
}

function cargoUnpublished(text) { return cargoManifestState(text).unpublished; }

const INTERNAL = {
  "json-parse": (s, ctx) => {
    const bad = [];
    for (const f of s.files) {
      const jsonc = /(^|\/)(tsconfig|jsconfig)(\.[^/]*)?\.json$|(^|\/)\.vscode\/[^/]+\.json$/.test(f);
      try { const text = ctx.read(f).replace(/^\uFEFF/, ""); JSON.parse(jsonc ? stripJsonComments(text) : text); } catch (e) { bad.push(`${f}: ${e.message}`); }
    }
    return bad;
  },
  "toml-parse": async (s, ctx) => {
    let parse;
    try { parse = await ctx.deps.loadToml(); } catch (e) { return { missing: `TOML parser unavailable: ${e.message}` }; }
    const bad = [];
    for (const f of s.files) { try { parse(ctx.read(f)); } catch (e) { bad.push(`${f}: ${String(e.message).split("\n")[0]}`); } }
    return bad;
  },
  "ghsa-audit": async (s, ctx) => {
    let lockText;
    try { lockText = ctx.read(s.lockFile); } catch (e) { return { code: "ADVISORY_DB", detail: `${s.lockFile} is unreadable (${e.message}); the GitHub advisory scan needs the committed lockfile` }; }
    try { return (await ghsaFindings({ lockText, fetchFn: ctx.deps.fetch ?? globalThis.fetch, cacheDir: ctx.ghsaCacheDir ?? null })).findings; }
    catch (e) { return { code: "ADVISORY_DB", detail: `the GitHub advisory database (OSV) could not be asked: ${e.message}; class A refuses to pass a lockfile it could not check against it, as it refuses cargo-audit without its database (connect once; the answer is then kept for the UTC day)` }; }
  },
  "dependency-freshness": async (s, ctx) => {
    let bin;
    try { bin = resolveOutdatedBin(); } catch (e) { return { advice: `dependency freshness not measured: ${e instanceof OutdatedUnavailableError ? e.message : `right-update could not be located (${e.message})`}` }; }
    let cachePath = null;
    try {
      const names = [".rightkit/update.json", "Cargo.lock", "pnpm-lock.yaml", "package.json"];
      const h = crypto.createHash("sha256");
      for (const n of names) { h.update(`${n}\0`); try { h.update(fs.readFileSync(path.join(ctx.contentRoot, n))); } catch { h.update("absent"); } }
      const dir = path.join(ctx.tmpRoot ?? os.tmpdir(), "rightkit-freshness-cache");
      cachePath = path.join(dir, `${h.digest("hex").slice(0, 32)}-${new Date().toISOString().slice(0, 13)}.json`);
      const hit = JSON.parse(fs.readFileSync(cachePath, "utf8"));
      if (typeof hit?.advice === "string") return { advice: hit.advice };
    } catch {  }
    const remember = (result) => {
      if (cachePath && typeof result?.advice === "string") {
        try { fs.mkdirSync(path.dirname(cachePath), { recursive: true }); fs.writeFileSync(cachePath, JSON.stringify({ advice: result.advice })); } catch {  }
      }
      return result;
    };
    let r;
    try { r = await ctx.deps.spawn(process.execPath, [bin, "check", "--json", "--repo", ctx.contentRoot], { cwd: ctx.contentRoot, encoding: "utf8", env: { ...ctx.deps.env, ...PNPM_NO_HOOKS_ENV }, timeout: 120_000, maxBuffer: 1 << 26 }); }
    catch (e) { return remember({ advice: `dependency freshness not measured: right-update check did not run (${e.message})` }); }
    let report = null;
    try { report = JSON.parse(String(r?.stdout ?? "")); } catch { report = null; }
    if (!report || !Array.isArray(report.entries)) return remember({ advice: `dependency freshness not measured: right-update check printed no report${r?.status ? ` (exit ${r.status})` : ""}` });
    const behind = report.entries.filter((e) => e.status === "outdated");
    const unjudged = report.entries.filter((e) => e.status === "unknown" || e.error).length;
    const named = behind.slice(0, 5).map((e) => `${e.name} ${e.pinned ?? "?"} -> ${e.latest ?? "?"}`).join(", ");
    return remember({ advice: `${behind.length} behind latest${named ? ` (${named}${behind.length > 5 ? ", ..." : ""})` : ""}${unjudged ? `; ${unjudged} not judged` : ""}` });
  },
  "feature-coverage": (s, ctx) => s.crates.flatMap((c) => featureCoverageProblems({ name: c.name, manifestText: ctx.read(c.manifest), sets: c.sets, unlinted: c.unlinted })),
  "swift-lock": (s, ctx) => {
    const exists = (f) => ctx.deps.exists(path.join(ctx.contentRoot, f));
    return s.lock.kind === "xcode" ? xcodeProjectLockProblems({ project: s.lock.dir, read: ctx.read, exists }) : packageLockProblems({ dir: s.lock.dir, read: ctx.read, exists });
  },
  "gradle-lock": (s, ctx) => gradleLockProblems({
    dir: s.dir, read: ctx.read, exists: (f) => ctx.deps.exists(path.join(ctx.contentRoot, f)),
    list: (d) => ctx.deps.readdir(path.join(ctx.contentRoot, d), { withFileTypes: true }).map((e) => ({ name: e.name, isDir: e.isDirectory() })),
  }),
  "python-lock": async (s, ctx) => {
    let parseToml;
    try { parseToml = await ctx.deps.loadToml(); } catch (e) { return { missing: `TOML parser unavailable: ${e.message}` }; }
    return pythonLockProblems({ dir: s.dir, names: ctx.deps.readdir(path.join(ctx.contentRoot, s.dir)).map(String), read: ctx.read, parseToml });
  },
  "qa-runner-version": (s, ctx) => qaRunnerVersionProblems({ root: ctx.contentRoot, files: ctx.trackedFiles ?? s.files ?? [], readFile: ctx.deps.readFile }),
  "signing-receipt-in-snapshot": (s, ctx) => signingReceiptInSnapshotProblems({ root: ctx.contentRoot, files: ctx.trackedFiles ?? s.files ?? [], readFile: ctx.deps.readFile }),
  "rightkit-version-feed": (s, ctx) => rightkitFeedAndLintTableProblems({ root: ctx.contentRoot, files: ctx.trackedFiles ?? s.files ?? [], tier: s.tier ?? ctx.tier ?? "compile", readFile: ctx.deps.readFile }),
  "signing-notary-readiness": async (s, ctx) => {
    const res = await signingReadinessOutcome({ platform: ctx.deps.platform, tier: s.tier ?? ctx.tier ?? "compile", hasMacTarget: s.hasMacTarget, checkHealth: ctx.deps.signingAgentHealth ?? null });
    return res.status === "fail" ? { code: res.code, detail: res.detail } : { advice: res.advice };
  },
  "broker-admission-probe": async (s, ctx) => {
    const res = await brokerAdmissionProbeOutcome({ brokerHost: ctx.brokerHost, env: ctx.deps.env, platform: ctx.deps.platform, queryStatus: ctx.deps.brokerAdmissionProbe ?? null });
    return res.status === "fail" ? { code: res.code, detail: res.detail } : { advice: res.advice };
  },
  "yaml-parse": async (s, ctx) => {
    let parse;
    try { parse = await ctx.deps.loadYaml(); } catch (e) { return { missing: `YAML parser unavailable: ${e.message}` }; }
    const bad = [];
    for (const f of s.files) { try { parse(ctx.read(f)); } catch (e) { bad.push(`${f}: ${e.message}`); } }
    return bad;
  },
  refuse: (s) => [s.detail],
  "advisory-exceptions": (s, ctx) => (s.dir === undefined
    ? checkAdvisoryExceptions({ root: ctx.contentRoot, readFile: ctx.read })
    : checkAdvisoryExceptions({ root: path.join(ctx.contentRoot, s.dir), readFile: (p) => ctx.read(path.join(s.dir, p)), exceptionsFile: s.exceptionsFile }).map((problem) => `${s.dir || "."}: ${problem}`)),
  "suite-api": async (s, ctx) => {
    const suiteApiFile = fileURLToPath(new URL("../../scripts/gen-suite-api.mjs", import.meta.url));
    const { suiteApiProblems } = await import(pathToFileURL(suiteApiFile).href);
    return suiteApiProblems((f) => ctx.read(f));
  },
  "ownership-catalog": (s, ctx) => (ctx.read(s.files[0]) === ctx.read(s.files[1]) ? [] : ["copy packages/release/rightkit-ownership.json to crates/rightkit-ownership/catalog/ownership-catalog.json"]),
  "changelog-version": (s, ctx) => {
    const version = (ctx.read(s.files[0]).match(/^version\s*=\s*"([^"]+)"/m) || [])[1];
    if (!version) return [];
    const heading = new RegExp(`^##\\s+\\[?${version.replace(/\./g, "\\.")}\\]?(\\s|$)`, "m");
    return heading.test(ctx.read(s.files[1])) ? [] : [`${s.files[1]} has no "## ${version}" heading`];
  },
  license: (s, ctx) => {
    const bad = [];
    for (const f of s.files) {
      const text = ctx.read(f);
      if (f.endsWith("Cargo.toml")) {
        if (!/^\s*(license|license-file)\s*(=|\.workspace)/m.test(text) && !cargoUnpublished(text)) bad.push(`${f}: no license or license-file`);
      } else {
        try { const m = JSON.parse(text); if (m.private !== true && !(typeof m.license === "string" && m.license.trim()) && !m.licenses) bad.push(`${f}: no license field`); } catch (e) { bad.push(`${f}: ${e.message}`); }
      }
    }
    return bad;
  },
  "secret-scan": async (s, ctx) => {
    // The repository-wide read is synchronous file I/O (seconds on a large tree): the default scanner runs on a worker
    // thread so the gate's event loop keeps serving other rows, seam I/O and broker answers meanwhile.
    const threaded = ctx.deps.scanSecrets === defaultScanSecrets;
    const scan = threaded ? null : await ctx.deps.scanSecrets();
    const skipSpec = await ignoredPathSkipSpec(ctx);
    const skip = threaded ? null : skipFromSpec(skipSpec);
    const bad = new Set();
    for (const dir of s.dirs) {
      const abs = path.join(ctx.contentRoot, dir);
      if (!ctx.deps.exists(abs)) { bad.add(`${dir}: directory not found`); continue; }
      const found = threaded
        ? await (await import("./secret-scan-thread.mjs")).scanSecretsOnThread(abs, { envTemplates: true, repoRoot: ctx.contentRoot, skipSpec })
        : scan(abs, { envTemplates: true, repoRoot: ctx.contentRoot, skip });
      for (const v of found) bad.add(v);
    }
    return [...bad];
  },
};

export const spanText = (ms) => (ms < 60_000 ? `${Math.max(0, Math.round(ms / 1000))} s` : `${Math.round(ms / 60_000)} min`);
export const scanOperationDeadlineMs = (limitMs) => Math.max(Math.floor(limitMs / 2), limitMs - 20_000);
export function scanOperationEnv(env, limitMs) {
  const deadline = operationDeadlineEnv({ env, deadlineMs: scanOperationDeadlineMs(limitMs) });
  if (Object.keys(deadline).length === 0) return {};
  return { ...deadline, ...(Object.keys(env ?? {}).some((k) => k.toUpperCase() === CANCEL_WAIT_ENV) ? {} : { [CANCEL_WAIT_ENV]: "15000" }) };
}

export function swiftScratchPath({ tmpRoot, roots, id }) {
  const real = (p) => { try { return fs.realpathSync.native(p); } catch { return path.resolve(p); } };
  const repo = real(roots.find(Boolean));
  const dir = path.join(real(tmpRoot), "rightkit-swift-scratch", crypto.createHash("sha256").update(repo).digest("hex").slice(0, 16), id.replace(/[^A-Za-z0-9._-]/g, "_"));
  for (const root of roots.filter(Boolean)) {
    const rel = path.relative(real(root), dir);
    if (rel === "" || (rel !== ".." && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel))) throw new Error(`the SwiftPM build directory ${dir} would be inside ${real(root)}; the gate's temp folder must lie outside the repository`);
  }
  return dir;
}

export function cargoReadTargetDir({ tmpRoot, roots }) {
  const real = (p) => { try { return fs.realpathSync.native(p); } catch { return path.resolve(p); } };
  const dir = real(fs.mkdtempSync(path.join(real(tmpRoot), "rk-cargo-read-")));
  for (const root of roots.filter(Boolean)) {
    const rel = path.relative(real(root), dir);
    if (rel === "" || (rel !== ".." && !rel.startsWith(`..${path.sep}`) && !path.isAbsolute(rel))) {
      fs.rmSync(dir, { recursive: true, force: true });
      throw new Error(`the Cargo output directory ${dir} would be inside ${real(root)}; the gate's temp folder must lie outside the repository`);
    }
  }
  return dir;
}

export async function runScans(plan, options = {}) {
  const deps = {
    spawn: defaultSpawnAsync,
    lookupSpawn: defaultSpawn, exists: fs.existsSync, readFile: (f) => fs.readFileSync(f, "utf8"), readdir: fs.readdirSync,
    env: process.env, platform: process.platform, execPath: process.execPath,
    loadToml: defaultLoadToml, loadYaml: defaultLoadYaml, scanSecrets: defaultScanSecrets, findRustfmt,
    ...options,
  };
  const classes = options.classes ?? [SCAN_CLASS.A, SCAN_CLASS.B];
  if (deps.gateSeam) seamRunState.open += 1;
  const exclude = options.exclude ?? (() => false);
  const signal = options.signal; const sig = signal ? { signal } : {};
  const { contentRoot, liveRoot, cargoLiveRoot = null } = plan.roots;
  const tmpRoot = options.tmpRoot ?? os.tmpdir();
  const rootDir = (r) => (r === "content" ? contentRoot : r === "parent" ? path.dirname(contentRoot) : r === "cargoLive" ? (cargoLiveRoot ?? liveRoot) : liveRoot);
  const selected = plan.scans.filter((s) => classes.includes(s.class) && !exclude(s));
  const ordered = [...selected.filter((s) => s.class === SCAN_CLASS.A), ...selected.filter((s) => s.class === SCAN_CLASS.B)];
  const brokerHost = options.brokerHost === true || Boolean(deps.gateSeam);
  const ctx = { deps, contentRoot, liveRoot, cargoLiveRoot, tmpRoot, brokerHost, tier: options.tier ?? "compile", read: (f) => deps.readFile(path.join(contentRoot, f)), trackedFiles: Array.isArray(options.trackedFiles) ? options.trackedFiles : null };
  const carriedCtx = { brokerHost, seam: Boolean(deps.gateSeam) };
  const brokerLive = options.brokerLive ?? null;
  const pollMs = options.brokerPollMs ?? ADMISSION_POLL_MS;
  const statusPoller = brokerLive ? createStatusPoller({ live: brokerLive, intervalMs: pollMs }) : null;
  const toolVersions = {}; const toolIdentities = {}; const advisoryDbs = new Map();
  const results = [];
  const batchFailureNotes = [];
  const cargoLedger = options.cargoLedger?.dir ? options.cargoLedger : null;
  const claimedTokens = new Set();
  const probeScans = new WeakSet();
  const cache = options.cache && typeof options.cache.read === "function" && typeof options.cache.write === "function" && typeof options.cache.digest === "function" ? options.cache : null;
  const cacheHits = [];
  const classACacheDecision = typeof options.classACacheForecast === "function" ? { fingerprints: [], forecast: [], actual: [], mismatches: [], dispatchedRows: [], retained: [] } : null;
  const classBCacheDecision = typeof options.classBCacheForecast === "function" ? { fingerprints: [], forecast: [], actual: [], mismatches: [], dispatchedRows: [], retained: [] } : null;
  const admittedB = new Map();
  const featureContextInputs = new Map();
  const workspaceFeatureMemo = new Map();
  const admittedA = new Map();
  const admissionToolFiles = new Map();
  const admissionTrusts = new Map();
  if (cache) { try { ctx.ghsaCacheDir = path.join(deps.advisoryCacheRoot ?? advisoryCacheRoot({ env: deps.env, platform: deps.platform }), "ghsa-audit"); } catch { ctx.ghsaCacheDir = null; } }
  let classAFailed = false;
  const priorA = options.priorClassA;
  const priorRows = Array.isArray(priorA?.scans) ? priorA.scans.filter((r) => r.class === SCAN_CLASS.A) : [];
  const checker = CHECKER_IDENTITY;
  const priorClassAValid = Boolean(priorA) && priorA.schema === SCAN_RESULT_SCHEMA && Boolean(plan.classDigests?.A) && Boolean(plan.inputDigest)
    && priorA.inputDigest === plan.inputDigest && Array.isArray(priorA.classes) && priorA.classes.includes(SCAN_CLASS.A)
    && priorA.classDigests?.A === plan.classDigests.A && digestScanSet(priorRows) === plan.classDigests.A && priorRows.every((r) => r.status === "pass")
    && typeof checker === "string" && priorA.checker === checker;
  const planA = plan.scans.filter((x) => x.class === SCAN_CLASS.A);
  const inCallA = classes.includes(SCAN_CLASS.A) && planA.length > 0 && selected.filter((x) => x.class === SCAN_CLASS.A).length === planA.length;
  const classBBlocked = !inCallA && !priorClassAValid && options.classAEarlier !== true;

  const toolCommand = (tool) => (tool === "node" ? deps.execPath : tool === "rustfmt" ? deps.findRustfmt({ env: deps.env, exists: deps.exists, readdir: deps.readdir, platform: deps.platform, spawn: deps.lookupSpawn }) : tool);
  const trustOf = (tool) => {
    if (!TRUSTED_SCAN_TOOLS.includes(tool)) return null;
    if (classACacheDecision && admissionTrusts.has(tool)) return admissionTrusts.get(tool);
    const trust = resolveTrustedScanTool(tool, { policy: options.toolPolicy, platform: deps.platform, ops: options.toolOps });
    if (classACacheDecision) admissionTrusts.set(tool, trust);
    return trust;
  };
  const observedCommand = (tool, command) => options.classAToolPaths?.[tool] ?? (["node", "rustfmt"].includes(tool) && path.isAbsolute(command ?? "") ? command : null);
  const commandStat = (file) => {
    const real = fs.realpathSync.native(file);
    const st = fs.statSync(real, { bigint: true });
    if (!st.isFile()) throw new Error(`${file} is not a regular tool file`);
    return `${real}\0${st.dev}:${st.ino}:${st.size}:${st.mtimeNs}:${st.ctimeNs}`;
  };
  const commandIdentity = (file) => {
    if (!admissionToolFiles.has(file)) {
      const stat = commandStat(file);
      const sha256 = sha256OfFile(file);
      if (commandStat(file) !== stat) throw new Error(`${file} changed while its tool identity was read`);
      admissionToolFiles.set(file, { stat, sha256 });
    }
    return admissionToolFiles.get(file).sha256;
  };
  const pnpmToolFiles = new Map();
  let pnpmIdentity = null;
  const currentPnpmIdentity = () => {
    const explained = explainWindowsPnpm(deps.env, { execPath: deps.execPath, readFile: (file) => {
      const stat = commandStat(file);
      const prior = pnpmToolFiles.get(file);
      if (prior?.stat === stat) return prior.bytes;
      const bytes = fs.readFileSync(file);
      if (commandStat(file) !== stat) throw new Error(`${file} changed while its tool identity was read`);
      pnpmToolFiles.set(file, { stat, bytes });
      return bytes;
    } });
    const components = explained.components;
    if (!components) throw new Error(`actual pnpm executable cannot be bound to Windows launcher bytes: ${explained.why}${explained.found ? ` (found ${explained.found})` : ""}${explained.run ? `; shim line ${JSON.stringify(explained.run)}` : ""}`);
    return { digest: sha256(canonicalJson(components)), program: components.find(([file]) => !/\.(cmd|bat)$/i.test(file))?.[0] ?? null };
  };
  const probeFlight = singleFlightProbe(async (tool, scanDir = null) => {
    let outcome;
    const trust = trustOf(tool);
    const command = trust ? (trust.ok ? trust.identity.path : null) : toolCommand(tool);
    if (trust && !trust.ok) outcome = { ok: false, code: trust.code, why: trust.why };
    else if (!command) outcome = { ok: false, why: "not found" };
    else {
      const cwd = (tool === "rustright" || (tool === "cargo" && cargoLiveRoot)) && scanDir ? scanDir : (deps.probeDir ?? probeDir());
      const probeMs = Number.isFinite(options.probeTimeoutMs) && options.probeTimeoutMs > 0 ? options.probeTimeoutMs : PROBE_TIMEOUT_MS;
      const signalFor = (ms) => (signal ? AbortSignal.any([signal, AbortSignal.timeout(ms)]) : AbortSignal.timeout(ms));
      const probeLedgerEnv = cargoLedger ? { [SCAN_TOKEN_ENV]: PROBE_LEDGER_TOKEN } : {};
      if (cargoLedger) claimedTokens.add(PROBE_LEDGER_TOKEN);
      const probeEnv = { ...deps.env, ...PNPM_NO_HOOKS_ENV, COREPACK_ENABLE_AUTO_PIN: "0", ...probeLedgerEnv };
      const rawProbe = (ms) => deps.spawn(command, PROBES[tool] ?? ["--version"], { cwd, env: probeEnv, signal: signalFor(ms) });
      const probeOnce = tool !== "pnpm" ? rawProbe : async (ms) => {
        let started = null;
        const { version, kept } = await pnpmVersionAnswerAsync({ cwd, env: probeEnv, remember: startsRealPrograms(deps.spawn), run: async () => { started = await rawProbe(ms); return started && !started.error && started.status === 0 ? String(started.stdout ?? "").trim() : null; } });
        return kept ? { status: 0, signal: null, stdout: `${version}
`, stderr: "" } : started;
      };
      let r = await probeOnce(probeMs);
      if (r?.cancelled && !signal?.aborted) r = await probeOnce(probeMs * 3);
      const timedOut = Boolean(r?.cancelled) && !signal?.aborted;
      if (!r || r.error || r.status !== 0) outcome = { ok: false, transient: timedOut, why: timedOut ? `${tool} --version did not answer within ${Math.round(probeMs / 1000)} s and again within ${Math.round((probeMs * 3) / 1000)} s (host busy)` : r?.error?.message ?? `exit ${r?.status}` };
      else {
        const text = String(r.stdout || r.stderr || "");
        const version = PROBE_VERSION[tool] ? PROBE_VERSION[tool](text) : text.split(/\r?\n/).find((l) => l.trim())?.trim() ?? "unknown";
        const identity = trust?.identity ?? null;
        outcome = { ok: true, command, version: version ?? "unknown", pinProblem: pinnedVersionProblem(tool, version) ?? (identity ? enrolledVersionProblem(identity, version ?? text) : null), ...(identity ? { identity } : {}) };
        if (identity) toolIdentities[tool] = { ...identity, probed: version ?? "unknown" };
      }
    }
    toolVersions[tool] = outcome.ok ? outcome.version : null;
    return outcome;
  });
  let rustrightAnswer = null;
  let rustrightFlight = null;
  const probe = async (tool, scanDir = null) => {
    if (tool !== "rustright") return probeBody(tool, scanDir);
    if (rustrightAnswer) return rustrightAnswer;
    if (options.brokerToolchain?.ok === true && typeof options.brokerToolchain.cargo?.version === "string") {
      const version = options.brokerToolchain.cargo.version;
      rustrightAnswer = { ok: true, command: toolCommand(tool), version, pinProblem: pinnedVersionProblem(tool, version), source: "broker-host-configuration" };
      toolVersions[tool] = version;
      return rustrightAnswer;
    }
    if (rustrightFlight) { const first = await rustrightFlight.catch(() => null); if (rustrightAnswer) return rustrightAnswer; if (first?.ok) return first; }
    if (rustrightAnswer) return rustrightAnswer;
    const flight = probeBody(tool, scanDir);
    rustrightFlight = flight;
    try { return await flight; } finally { if (rustrightFlight === flight) rustrightFlight = null; }
  };
  const probeBody = async (tool, scanDir = null) => {
    const trust = trustOf(tool);
    const command = trust ? (trust.ok ? trust.identity.path : null) : toolCommand(tool);
    const observed = classACacheDecision ? observedCommand(tool, command) : null;
    const windowsPnpm = classACacheDecision && tool === "pnpm" && deps.platform === "win32";
    if (windowsPnpm) pnpmIdentity ??= currentPnpmIdentity();
    const bytes = classACacheDecision ? trust?.identity?.sha256 ?? (observed ? commandIdentity(observed) : windowsPnpm ? pnpmIdentity.digest : null) : undefined;
    const cwd = (tool === "rustright" || (tool === "cargo" && cargoLiveRoot)) && scanDir ? scanDir : (deps.probeDir ?? probeDir());
    const key = sha256(canonicalJson({ tool, command, cwd, args: PROBES[tool] ?? ["--version"], env: deps.env, ...(bytes ? { bytes } : {}) }));
    const neutral = cwd === (deps.probeDir ?? neutralDir);
    const probeFile = observed ?? (windowsPnpm ? pnpmIdentity.program : null) ?? command;
    const boundFile = Boolean(bytes) && !windowsPnpm && typeof probeFile === "string" && path.isAbsolute(probeFile);
    const lastingEnv = boundFile ? /^(RUSTUP_TOOLCHAIN|RUSTUP_HOME|CARGO_HOME|RUSTC|COREPACK_HOME|PNPM_HOME)$/ : /^(PATH|Path|RUSTUP_TOOLCHAIN|RUSTUP_HOME|CARGO_HOME|RUSTC|COREPACK_HOME|PNPM_HOME)$/;
    const lasting = sha256(canonicalJson({ tool, command, args: PROBES[tool] ?? ["--version"], cwd: neutral ? "(neutral)" : tool === "rustright" ? "(any workspace)" : cwd, env: Object.fromEntries(Object.entries(deps.env ?? {}).filter(([k]) => lastingEnv.test(k)).sort()), ...(bytes ? { bytes } : {}) }));
    const answers = probeAnswersOf(deps.spawn); const remembered = answers.get(key) ?? storedProbe(cache, tool, probeFile, lasting, deps.statFile);
    if (remembered) { answers.set(key, remembered); toolVersions[tool] = remembered.version; if (remembered.identity) toolIdentities[tool] = { ...remembered.identity, probed: remembered.version }; return remembered; }
    const outcome = await probeFlight(key, tool, scanDir);
    if (outcome?.ok) { answers.set(key, outcome); storeProbe(cache, tool, probeFile, lasting, outcome, deps.statFile); }
    if (tool === "rustright" && outcome?.ok && !outcome.pinProblem) rustrightAnswer = outcome;
    return outcome;
  };

  const jobs = Math.max(1, Number(options.jobs ?? 1) || 1);
  const testJobs = Math.max(1, Number(options.testJobs ?? jobs) || jobs);
  const quietLane = options.quietLane && typeof options.quietLane.acquire === "function" ? options.quietLane : null;
  const onResult = typeof options.onResult === "function" ? options.onResult : () => {};
  const total = ordered.length; let done = 0;
  async function runOne(s, extraEnv = null) {
    const row = await runOneBody(s, extraEnv);
    if (row.status === "fail" && s.class === SCAN_CLASS.A) classAFailed = true;
    return row;
  }
  async function runOneBody(s, extraEnv = null) {
    if (signal?.aborted) return { id: s.id, class: s.class, command: s.command, tool: s.tool ?? null, toolVersion: null, status: "not-run", code: "CANCELLED", detail: "cancelled before it started" };
    if (s.class === SCAN_CLASS.A && classACacheDecision?.mismatches.length) return { id: s.id, class: s.class, command: s.command, tool: s.tool ?? null, toolVersion: null, status: "not-run", code: "CLASS_A_CACHE_DISAGREEMENT", detail: "Class A cache admission refused before dispatch" };
    if (s.class === SCAN_CLASS.B && classBCacheDecision?.mismatches.length) return { id: s.id, class: s.class, command: s.command, status: "not-run", code: "CLASS_B_CACHE_DISAGREEMENT", detail: "Class B cache admission refused before dispatch" };
    const started = Date.now();
    const scanStarted = performance.now();
    let row = await scanRow(s, extraEnv);
    if (row.status === "fail" && row.code === "TIMEOUT" && s.class === SCAN_CLASS.A && s.kind !== "test" && !signal?.aborted && !classACacheDecision) {
      const first = row;
      row = await scanRow(s, extraEnv);
      row = { ...row, retried: { code: first.code, detail: first.detail, timing: first.timing ?? null } };
    }
    row = { ...row, scanElapsedMs: performance.now() - scanStarted };
    done += 1;
    try { onResult(row, { done, total, seconds: Math.round((Date.now() - started) / 1000) }); } catch {  }
    return row;
  }
  const aScans = ordered.filter((s) => s.class === SCAN_CLASS.A);
  const bScans = ordered.filter((s) => s.class === SCAN_CLASS.B);
  const plannedIds = new Set(bScans.map((x) => x.id));
  const settledRows = new Map(); const rowWaiters = new Map();
  const settle = (id, row) => { settledRows.set(id, row); const waiters = rowWaiters.get(id); if (waiters) { rowWaiters.delete(id); for (const w of waiters) w(row); } };
  const waitForRow = (id, ms) => (settledRows.has(id) ? Promise.resolve(settledRows.get(id)) : new Promise((resolve) => {
    const done = (row) => { clearTimeout(timer); resolve(row); };
    const timer = setTimeout(() => { const waiters = rowWaiters.get(id); if (waiters) rowWaiters.set(id, waiters.filter((w) => w !== done)); resolve(null); }, Math.max(1, ms));
    if (!rowWaiters.has(id)) rowWaiters.set(id, []);
    rowWaiters.get(id).push(done);
  }));
  const verdictFiles = new Map();
  const ensureVerdict = (cwd) => {
    const ws = normalizeWorkspace(cwd ?? ".");
    if (!verdictFiles.has(ws)) verdictFiles.set(ws, (async () => verdictForRun({ seam: deps.gateSeam, workspace: ws, classARows: classes.includes(SCAN_CLASS.A) ? results.filter((r) => r.class === SCAN_CLASS.A).map((r) => ({ id: r.id, status: r.status })) : null }))());
    return verdictFiles.get(ws);
  };
  const aJobs = Math.max(1, Number(options.classAJobs ?? jobs) || jobs);
  const classALanes = [];
  if (classACacheDecision) await admitClassACache();
  {
    const slots = new Array(aScans.length);
    if (classACacheDecision?.mismatches.length) classAFailed = true;
    const content = []; const tests = []; const quietTests = [];
    aScans.forEach((s, i) => (s.kind === "test" ? (s.quiet === true ? quietTests : tests) : content).push(i));
    const drain = (queue, extraEnv = null, laneCount = 1) => {
      const readyAt = Date.now();
      return async () => {
        while (queue.length) {
          const i = queue.shift();
          const startedAt = Date.now();
          await null;
          slots[i] = aScans[i].kind === "test" && classAFailed
            ? { id: aScans[i].id, class: aScans[i].class, command: aScans[i].command, tool: aScans[i].tool ?? null, toolVersion: null, status: "not-run", detail: "a class A content check failed; the class A tests start only after it passes" }
            : await runOne(aScans[i], extraEnv);
          classALanes.push({ id: aScans[i].id, readyAt, startedAt, endedAt: Date.now(), lanes: laneCount });
        }
      };
    };
    await Promise.all([...new Map(content.map((i) => { const s = aScans[i]; return [`${s.tool ?? ""}\0${s.cwd ?? ""}`, s]; }).values())].map((s) => probe(s.tool, path.join(rootDir(s.root), s.cwd ?? "")).catch(() => null)));
    await Promise.all(Array.from({ length: aJobs }, drain(content, null, aJobs)));
    await Promise.all(Array.from({ length: testJobs }, drain(tests, null, testJobs)));
    if (quietTests.length) {
      for (const i of quietTests) {
        if (classAFailed || signal?.aborted) {
          slots[i] = { id: aScans[i].id, class: aScans[i].class, command: aScans[i].command, tool: aScans[i].tool ?? null, toolVersion: null, status: "not-run", detail: signal?.aborted ? "cancelled" : "a class A check failed; the quiet suites start only on a green class A" };
          continue;
        }
        if (admittedA.get(aScans[i].id)?.isHit) {
          slots[i] = await runOne(aScans[i]);
          continue;
        }
        let lease = null;
        if (quietLane) { try { lease = (await quietLane.acquire({ ttlMs: QUIET_LEASE_MAX_MS })) ?? null; } catch { lease = null; } }
        if (!lease && options.requireQuietLease) {
          slots[i] = { id: aScans[i].id, class: aScans[i].class, command: aScans[i].command, tool: aScans[i].tool ?? null, toolVersion: null, status: "fail", code: "QUIET_LEASE_UNAVAILABLE", detail: "the broker's quiet lease could not be held; this conflict-prone suite does not run alongside other jobs on a managed host. Run again when the broker can grant the lease." };
          classAFailed = true;
          continue;
        }
        try { slots[i] = await runOne({ ...aScans[i], timeoutMs: Math.min(scanTimeoutMs(aScans[i], options), QUIET_SCAN_MAX_MS) }, lease?.env ?? null); } finally {
          if (lease && typeof quietLane.release === "function") { try { await quietLane.release(lease.id); } catch {  } }
        }
      }
    }
    results.push(...slots);
    if (classACacheDecision) await Promise.all([...admittedA.values()].map((item) => item.scan.return()));
  }
  {
    const slots = new Array(bScans.length);
    const lanes = { compile: [], doc: [], tests: [], quiet: [] };
    bScans.forEach((s, i) => lanes[laneOf(s)].push(i));
    const bJobs = Math.max(1, Number(options.classBJobs ?? (brokerHost ? LOCAL_CLASS_B_JOBS : 1)) || 1);
    const failedRow = (i, error) => ({ id: bScans[i].id, class: bScans[i].class, command: bScans[i].command, tool: bScans[i].tool ?? null, toolVersion: null, status: "fail", code: "SCAN_ERROR", detail: String(error?.message ?? error) });
    const groupOf = new Map();
    const targetAt = (i) => bScans[i].batchable.target ?? null;
    if (options.classBBatching === true) {
      const byKey = new Map();
      bScans.forEach((s, i) => { if (s.batchable && !s.deferred && (laneOf(s) === "compile" || laneOf(s) === "doc" || (options.groupTests !== false && laneOf(s) === "tests" && (s.runOutside || s.e2e === true) && (/^test:rust/.test(s.id) || s.publisherRustTest === true)))) { if (!byKey.has(s.batchable.key)) byKey.set(s.batchable.key, []); byKey.get(s.batchable.key).push(i); } });
      for (const all of byKey.values()) {
        const parts = new Map();
        for (const i of all) {
          const s = bScans[i];
          const part = s.batchable.target ?? "";
          if (!parts.has(part)) parts.set(part, []); parts.get(part).push(i);
        }
        for (const members of parts.values()) if (members.length > 1) { const group = { members, promise: null }; for (const i of members) groupOf.set(i, group); }
      }
    }
    const batchScanOf = (idx) => {
      const lead = bScans[idx.find((i) => bScans[i].args.includes("--target")) ?? idx[0]];
      const { batchable: _batchable, ...plain } = lead; void _batchable;
      if (idx.some((i) => bScans[i].provesPublisher === true)) plain.provesPublisher = true;
      const crates = [...new Set(idx.map((i) => bScans[i].batchable.crate))];
      const targets = [...new Set(idx.map((i) => targetAt(i)).filter(Boolean))];
      let args = [...lead.args.slice(0, lead.batchable.at), ...crates.flatMap((c) => ["-p", c]), ...lead.args.slice(lead.batchable.at + 2)];
      if (idx.some((i) => Array.isArray(bScans[i].batchable.features))) {
        const all = [...new Set(idx.flatMap((i) => bScans[i].batchable.features ?? []))];
        const stop = args.indexOf("--") < 0 ? args.length : args.indexOf("--");
        const out = []; for (let i = 0; i < args.length; i += 1) { const w = args[i]; if (i < stop && (w === "--features" || w === "-F")) { i += 1; continue; } if (i < stop && /^(?:--features=|-F.)/.test(w)) continue; out.push(w); }
        const cut = out.indexOf("--"); args = all.length ? (cut < 0 ? [...out, "--features", all.join(",")] : [...out.slice(0, cut), "--features", all.join(","), ...out.slice(cut)]) : out;
      }
      if (targets.length > 1) { const t = args.indexOf("--target"); if (t >= 0) args = [...args.slice(0, t), ...targets.flatMap((x) => ["--target", x]), ...args.slice(t + 2)]; }
      if (targets.length > 1) plain.env = Object.assign({}, ...idx.map((i) => bScans[i].env ?? {}));
      const units = [...new Set(idx.map((i) => bScans[i].batchable.unit))].map((u) => targets.length > 1 ? u : u);
      const memberKey = idx.map((i) => `${bScans[i].batchable.unit}@${targetAt(i) ?? ""}`);
      const sub = lead.publisherPhase ? lead.args[lead.args[0] === "cargo" ? 1 : 0] : null;
      const stage = sub ? (sub === "clippy" ? "clippy" : sub === "doc" ? "doc" : sub === "test" ? "test" : "check") : /^clippy/.test(lead.id) ? "clippy" : /^doc:/.test(lead.id) ? "doc" : /^test:rust/.test(lead.id) ? "test" : "check";
      const jsonMessages = args.some((a) => /^--message-format=json/.test(a));
      const id = `${stage}:batch:${sha256(`${lead.batchable.key}\0${memberKey.join("\0")}`).slice(0, 8)}`;
      if (stage === "doc") { const jargs = jsonMessages ? args : [...args, "--message-format=json"]; return { ...plain, id, args: jargs, captureJson: true, command: commandText({ ...plain, env: {}, args: jargs }), batch: { units, members: idx.map((i) => bScans[i].id) } }; }
      if (stage === "test") return { ...plain, id, args, testGroup: idx.map((i) => ({ id: bScans[i].id, crate: bScans[i].batchable.crate })), command: commandText({ ...plain, env: {}, args }), batch: { units, members: idx.map((i) => bScans[i].id) } };
      if (jsonMessages) return { ...plain, id, args, captureJson: true, command: commandText({ ...plain, env: {}, args }), batch: { units, members: idx.map((i) => bScans[i].id) } };
      if (!args.some((a) => /^--message-format/.test(a))) {
        const cut = args.indexOf("--"); const jargs = cut < 0 ? [...args, "--message-format=json"] : [...args.slice(0, cut), "--message-format=json", ...args.slice(cut)];
        return { ...plain, id, args: jargs, captureJson: true, command: commandText({ ...plain, env: {}, args: jargs }), batch: { units, members: idx.map((i) => bScans[i].id) } };
      }
      return { ...plain, id, args, command: commandText({ ...plain, env: {}, args }), batch: { units, members: idx.map((i) => bScans[i].id) } };
    };
    const runGroup = async (idx, extraEnv, budget, probed = false) => {
      if (classBCacheDecision && !classAFailed && !classBBlocked && !signal?.aborted) {
        const ready = bPreparedGroups.get(idx[0]);
        for (const i of ready.hits) slots[i] = await runOne(bScans[i], extraEnv);
        await Promise.all(ready.parts.map((part) => part.length === 1
          ? runOne(bScans[part[0]], extraEnv).then((row) => { slots[part[0]] = row; })
          : runGroupBody(part, extraEnv)));
        return;
      }
      if (probed || !cache || idx.length < 2 || signal?.aborted) return runParts(idx, extraEnv, budget);
      const started = Date.now();
      const looked = await Promise.all(idx.map(async (i) => { const copy = { ...bScans[i] }; probeScans.add(copy); try { return [i, await scanRow(copy, extraEnv)]; } catch (error) { return [i, { ...failedRow(i, error) }]; } }));
      const missing = [];
      for (const [i, r] of looked) {
        if (r.cached === true) { slots[i] = { ...r, id: bScans[i].id, command: bScans[i].command }; done += 1; try { onResult(slots[i], { done, total, seconds: Math.round((Date.now() - started) / 1000) }); } catch {  } }
        else if (options.cacheLookupOnly) slots[i] = { ...r, id: bScans[i].id, command: bScans[i].command };
        else missing.push(i);
      }
      if (options.cacheLookupOnly || !missing.length) return;
      await runParts(missing, extraEnv, budget);
    };
    const runParts = async (idx, extraEnv, budget) => {
      if (idx.length === 1) { slots[idx[0]] = await runOne(bScans[idx[0]], extraEnv).catch((error) => failedRow(idx[0], error)); return; }
      await runGroupBody(idx, extraEnv, budget);
    };
    const runGroupBody = async (idx, extraEnv, budget = { remaining: Math.min(2 * idx.length - 1, 31) }) => {
      if (budget.remaining <= 0 || signal?.aborted) {
        for (const i of idx) slots[i] = { ...failedRow(i, "batch attribution was not run"), code: signal?.aborted ? "CANCELLED" : "BATCH_BUDGET", detail: signal?.aborted ? "batch attribution was cancelled" : "batch attribution budget exhausted" };
        return;
      }
      budget.remaining -= 1;
      if (idx.length === 1) { const i = idx[0]; slots[i] = await runOne(bScans[i], extraEnv).catch((error) => failedRow(i, error)); return; }
      const started = Date.now();
      const bs = batchScanOf(idx);
      let row;
      try { row = await scanRow(bs, extraEnv); } catch (error) { row = { id: bs.id, status: "fail", code: "SCAN_ERROR", detail: String(error?.message ?? error) }; }
      if (row.memberRuns && !signal?.aborted) {
        idx.forEach((i) => {
          const m = bScans[i]; const v = row.memberRuns[m.id] ?? { status: "fail", code: "TEST_GROUP", detail: `${m.id}: the test group ${row.id} produced no run for this member` };
          const own = { id: m.id, class: m.class, command: m.command, batchCommand: row.command, batchedWith: { id: row.id, units: bs.batch.units }, tool: m.tool ?? null, toolVersion: row.toolVersion ?? null, ...(row.seam ? { seam: true, seamSettled: row.seamSettled === true } : {}), status: v.status, ...(v.code ? { code: v.code } : {}), ...(v.detail ? { detail: v.detail } : {}), ...(v.results ? { results: v.results } : {}), ...(v.testRun ? { testRun: v.testRun } : {}), ...(v.acceptedBinaries ? { acceptedBinaries: v.acceptedBinaries } : {}), ...(v.executableProof ? { executableProof: v.executableProof } : {}), ...(row.snapshotEvidence ? { snapshotEvidence: row.snapshotEvidence } : {}), ...(row.cached ? { cached: true } : {}), ...(row.cacheMiss ? { cacheMiss: row.cacheMiss } : {}) };
          slots[i] = own; done += 1; settle(m.id, own);
          try { onResult(own, { done, total, seconds: Math.round((Date.now() - started) / 1000) }); } catch {  }
        });
        return;
      }
      const verdicts = row.status === "fail" && row.code !== "SIGNAL" && row.code !== "CRASH" && bs.captureJson && row.jsonSummary?.records > 0 && !signal?.aborted ? docVerdicts(row.jsonSummary, idx.map((i) => bScans[i].batchable.unit), idx.map((i) => bScans[i].batchable.crate)) : null;
      if (verdicts && !signal?.aborted) {
        batchFailureNotes.push(`class B batching: grouped doc invocation ${bs.id} (${idx.length} crates: ${bs.batch.units.join(", ")}) failed (EXIT) and was attributed per crate from its --message-format=json output, not bisected; failing: ${verdicts.filter((v) => v.fail).map((v) => v.unit).join(", ") || "none named"}`);
        idx.forEach((i, k) => {
          const m = bScans[i]; const v = verdicts[k];
          const own = { id: m.id, class: m.class, command: m.command, batchCommand: row.command, tool: m.tool ?? null, toolVersion: row.toolVersion ?? null, ...(row.seam ? { seam: true, seamSettled: row.seamSettled === true } : {}), status: v.fail ? "fail" : "pass", ...(v.fail ? { code: "EXIT", detail: `${row.id} (${idx.length} crates: ${bs.batch.units.join(", ")}): ${v.detail}` } : {}), ...(row.cached ? { cached: true } : {}), timing: row.timing ?? null, batchedWith: { id: row.id, units: bs.batch.units }, batchFailure: { id: bs.id, units: bs.batch.units, command: row.command, ...(row.authenticatedFailure ? { authenticatedFailure: row.authenticatedFailure } : {}), ...(row.snapshotEvidence ? { snapshotEvidence: row.snapshotEvidence } : {}), detail: "the grouped doc invocation failed; this row's verdict is its own, read from the invocation's JSON messages" }, ...(row.identities ? { identities: row.identities } : {}) };
          slots[i] = own; done += 1; settle(m.id, own);
          try { onResult(own, { done, total, seconds: Math.round((Date.now() - started) / 1000) }); } catch {  }
        });
        const multi = new Set(idx.map((i) => targetAt(i)).filter(Boolean)).size > 1;
        if (multi && !signal?.aborted && !classBCacheDecision) {
          const redo = idx.filter((i) => slots[i]?.status === "fail");
          await Promise.all(redo.map(async (i) => { const alone = await runOne(bScans[i], extraEnv).catch((error) => failedRow(i, error)); slots[i] = { ...alone, batchFailure: { id: bs.id, units: bs.batch.units, command: row.command, detail: "the multi-target invocation failed for this crate; this target ran alone" } }; }));
        }
        return;
      }
      for (const i of idx) {
        const m = bScans[i];
        const own = { id: m.id, class: m.class, command: m.command, batchCommand: row.command, tool: m.tool ?? null, toolVersion: row.toolVersion ?? null, ...(row.seam ? { seam: true, seamSettled: row.seamSettled === true } : {}), status: row.status, ...(row.code ? { code: row.code } : {}), ...(row.detail ? { detail: row.status === "fail" ? `${row.id} (${idx.length} crates: ${bs.batch.units.join(", ")}): ${row.detail}` : row.detail } : {}), ...(row.cached ? { cached: true } : {}), timing: row.timing ?? null, batchedWith: { id: row.id, units: bs.batch.units }, ...(row.authenticatedFailure ? { authenticatedFailure: row.authenticatedFailure } : {}), ...(row.snapshotEvidence ? { snapshotEvidence: row.snapshotEvidence } : {}), ...(row.identities ? { identities: row.identities } : {}), ...(row.log ? { log: row.log } : {}), ...(row.cacheMiss ? { cacheMiss: row.cacheMiss } : {}), ...(options.cacheLookupOnly ? { lookupMiss: row.lookupMiss === true, uncacheable: row.uncacheable === true } : {}) };
        slots[i] = own; done += 1; settle(m.id, own);
        try { onResult(own, { done, total, seconds: Math.round((Date.now() - started) / 1000) }); } catch {  }
      }
    };
    const runB = async (i, extraEnv = null) => {
      const group = groupOf.get(i);
      if (!group) return runOne(bScans[i], extraEnv);
      if (!group.promise) group.promise = runGroup(group.members, extraEnv);
      await group.promise;
      return slots[i] ?? failedRow(i, "its batched invocation produced no row");
    };
    const drain = async (queue, extraEnv = null) => {
      const busy = new Set(); const running = new Set();
      const keyOf = (i) => bScans[i].executionWorkspace ?? bScans[i].cwd ?? ".";
      while (queue.length || running.size) {
        const at = running.size < bJobs ? queue.findIndex((i) => !busy.has(keyOf(i))) : -1;
        if (at === -1) { await Promise.race(running); continue; }
        const [i] = queue.splice(at, 1); const key = keyOf(i); busy.add(key);
        const job = runB(i, extraEnv)
          .catch((error) => failedRow(i, error))
          .then((row) => { slots[i] = row; settle(bScans[i].id, row); }).finally(() => { busy.delete(key); running.delete(job); });
        running.add(job);
      }
    };
    // GC-A35: `options.dispatchGate` (a promise of true or false) holds this pass's sends until the compile stage's local steps
    // (sidecar builds, web-build, windows-identity, staging) end, so the pass plans and looks up its rows while they run.
    let dispatchGateResult = null;
    const dispatchGate = () => (dispatchGateResult ??= options.dispatchGate ? Promise.resolve(options.dispatchGate).then((go) => go !== false, () => false) : Promise.resolve(true));
    const bPreparedGroups = new Map();
    if (classBCacheDecision && !classAFailed && !classBBlocked && !signal?.aborted) {
      await admitClassBCache();
    }
    async function admitClassBCache() {
      const decision = classBCacheDecision;
      const staged = [];
      const stage = async (scan, members) => {
        const item = { decision, members, owned: { cargoReadTarget: null }, timing: { invocationId: crypto.randomUUID(), elapsedMs: null, cacheLookupMs: null, executionMs: null }, started: performance.now(), observed: new Map() };
        const prepared = scan.quiet === true ? { ...scan, timeoutMs: Math.min(scanTimeoutMs(scan, options), QUIET_SCAN_MAX_MS) } : scan;
        item.scan = scanRowIn(prepared, null, item.owned, item.timing, item);
        item.invocationScan = scan;
        const first = await item.scan.next();
        item.fingerprint = first.done ? classAFingerprint(scan, null, null, null, first.value.detail ?? "row not available") : first.value;
        item.done = first.done;
        if (first.done) item.actual = { id: scan.id, actual: "blocked", reason: first.value.detail ?? "row not available" };
        staged.push(item);
        return item;
      };
      const lookup = async (item) => {
        if (!item.done) {
          const next = await item.scan.next();
          item.actual = next.done ? { id: item.fingerprint.id, actual: "blocked", reason: next.value.detail ?? "lookup did not complete" } : next.value;
        }
      };
      const selected = [];
      let memberPredictions = new Map();
      try {
        const singles = await Promise.all(bScans.map((scan, i) => stage(scan, [i])));
        decision.memberFingerprints = Object.freeze(singles.map((item) => Object.freeze({ ...item.fingerprint, invocationId: item.fingerprint.id })));
        const supplied = await options.classBCacheForecast(decision.memberFingerprints, { phase: "members" });
        if (!Array.isArray(supplied)) throw new TypeError("expected an array of member forecasts");
        const predicted = new Map();
        for (const row of supplied) {
          if (typeof row?.id !== "string" || !["hit", "run", "uncacheable"].includes(row.expected) || (row.status !== undefined && !["pass", "fail"].includes(row.status)) || predicted.has(row.id)) throw new Error("invalid or duplicate member forecast: " + row?.id);
          predicted.set(row.id, Object.freeze({ ...row }));
        }
        if (predicted.size !== singles.length || singles.some((item) => !predicted.has(item.fingerprint.id))) throw new Error("member forecast differs from complete selected row set");
        decision.memberForecast = Object.freeze([...predicted.values()]);
        for (const item of singles) {
          const source = predicted.get(item.fingerprint.id).source;
          if (!source) continue;
          if (source.memberKey !== item.fingerprint.key || !source.scan?.batch?.members?.includes(item.fingerprint.id) || !/^[0-9a-f]{64}$/.test(source.key ?? "") || !/^[0-9a-f]{64}$/.test(source.rowDigest ?? "")) throw new Error(item.fingerprint.id + ": invalid retained invocation source");
          item.source = source;
          item.fingerprint = Object.freeze({ ...item.fingerprint, key: source.key, failureKey: null, invocationId: source.scan.id, coveredBy: source.scan.id, memberFingerprint: item.fingerprint });
        }
        memberPredictions = predicted;
        const seen = new Set();
        for (let i = 0; i < bScans.length; i++) {
          const group = groupOf.get(i);
          if (!group) { selected.push(singles[i]); continue; }
          if (seen.has(group)) continue;
          seen.add(group);
          const hits = group.members.filter((n) => predicted.get(bScans[n].id).expected === "hit");
          const missing = group.members.filter((n) => predicted.get(bScans[n].id).expected !== "hit");
          selected.push(...hits.map((n) => singles[n]));
          const parts = missing.length ? [missing] : [];
          for (const part of parts) {
            const item = part.length === 1 ? singles[part[0]] : await stage(batchScanOf(part), part);
            selected.push(item);
          }
          const prepared = { hits, parts };
          for (const n of group.members) bPreparedGroups.set(n, prepared);
        }
      } catch (error) {
        decision.mismatches.push({ id: "class-b", expected: null, actual: "blocked", reason: String(error?.message ?? error) });
      }
      const memberById = new Map(decision.memberFingerprints?.map((row) => [row.id, row]));
      const logical = selected.flatMap((item) => item.members.map((i) => ({ item, fingerprint: Object.freeze({ ...item.fingerprint, id: bScans[i].id, invocationId: item.source?.scan.id ?? item.fingerprint.id, memberFingerprint: memberById.get(bScans[i].id), ...(item.members.length > 1 ? { coveredBy: item.fingerprint.id } : {}) }) })));
      decision.fingerprints = Object.freeze(logical.map(({ fingerprint }) => fingerprint));
      const forecasts = new Map();
      const mismatch = (id, expected, actual, reason, more = {}) => decision.mismatches.push({ id, expected, actual, reason, ...more });
      try {
        const supplied = await options.classBCacheForecast(decision.fingerprints, { phase: "invocations" });
        if (!Array.isArray(supplied)) throw new TypeError("expected an array of row forecasts");
        for (const entry of supplied) {
          if (typeof entry?.id !== "string" || !["hit", "run", "uncacheable"].includes(entry.expected) || (entry.status !== undefined && !["pass", "fail"].includes(entry.status))) mismatch(entry?.id ?? "class-b", null, null, "invalid forecast row");
          else if (forecasts.has(entry.id)) mismatch(entry.id, entry.expected, null, "duplicate forecast row");
          else forecasts.set(entry.id, Object.freeze({ ...entry }));
        }
      } catch (error) { mismatch("class-b", null, null, String(error?.message ?? error)); }
      decision.forecast = Object.freeze([...forecasts.values()]);
      await Promise.all(staged.map(lookup));
      const singles = staged.filter((item) => item.members.length === 1 && !item.fingerprint.id.includes(":batch:"));
      decision.memberActual = singles.map((item) => ({ ...item.actual }));
      for (const item of singles) {
        const expected = memberPredictions.get(item.fingerprint.id);
        if (!expected) continue;
        const issue = classACacheMismatch(expected, item.actual, item.fingerprint);
        if (issue) decision.mismatches.push({ ...issue, phase: "members" });
      }
      const ids = new Set();
      for (const { item, fingerprint } of logical) {
        const { id, problem } = fingerprint;
        if (ids.has(id)) mismatch(id, forecasts.get(id)?.expected, null, "duplicate planned row");
        ids.add(id);
        if (problem) mismatch(id, forecasts.get(id)?.expected, "blocked", problem);
        const actual = { ...item.actual, id, invocationId: fingerprint.invocationId };
        decision.actual.push(actual);
        if (!forecasts.has(id)) mismatch(id, null, actual.actual, "missing forecast row");
        else {
          const expected = forecasts.get(id);
          const issue = classACacheMismatch(expected, actual, fingerprint); if (issue) decision.mismatches.push(issue);
          for (const field of ["invocationId", "coveredBy"]) if (Object.hasOwn(expected, field) && expected[field] !== fingerprint[field]) mismatch(id, expected[field], fingerprint[field], `${field} differs from forecast`);
        }
      }
      for (const entry of decision.forecast) if (!ids.has(entry.id)) mismatch(entry.id, entry.expected, null, "unexpected forecast row");
      // GC-A35: the keys come from the commit's tree, so the decision above was made while the compile stage's local steps ran;
      // the checks below compare the store and the tools with what was looked up, so they run once those steps are done.
      await dispatchGate();
      if (!decision.mismatches.length) for (const item of staged) for (const [key, observed] of item.observed) {
        const current = cacheReadOutcome(key);
        if (cacheEntryIdentity(current.entry) !== observed.identity || current.issue !== observed.issue) mismatch(item.fingerprint.id, null, "blocked", "cache entry changed between lookup and dispatch", { key, storeIssue: current.issue });
      }
      if (!decision.mismatches.length) for (const [command, binding] of admissionToolFiles) {
        try { if (commandStat(command) !== binding.stat) mismatch("class-b", null, "blocked", `${command} changed between fingerprint and dispatch`); }
        catch (error) { mismatch("class-b", null, "blocked", String(error?.message ?? error)); }
      }
      if (!decision.mismatches.length) for (const item of staged) for (const identity of item.toolIdentities ?? []) {
        const changed = trustedScanToolProblem(identity, { ops: options.toolOps });
        if (changed) mismatch(item.fingerprint.id, null, "blocked", changed.detail);
      }
      if (!decision.mismatches.length) for (const item of staged) if (item.receiptProof && !retainedReceiptValid(item.receiptProof)) mismatch(item.fingerprint.id, "hit", "blocked", "retained invocation receipt changed between lookup and dispatch");
      for (const item of staged) {
        if (!decision.mismatches.length && selected.includes(item)) admittedB.set(item.fingerprint.id, item);
        else await item.scan.return();
      }
    }
    const fastDiagIndices = [...lanes.compile, ...lanes.doc];
    const fastDiagFailed = () => !options.cacheLookupOnly && !options.continueAfterFastDiagFailure && fastDiagIndices.some((i) => slots[i]?.status === "fail");
    const skipTestsAfterFastDiag = () => {
      for (const i of lanes.tests) {
        if (!slots[i]) slots[i] = { id: bScans[i].id, class: bScans[i].class, command: bScans[i].command, tool: bScans[i].tool ?? null, toolVersion: null, status: "not-run", code: "SKIPPED_FAST_DIAG_FAILED", detail: "skipped because clippy/doc failed" };
      }
    };
    const stepsBefore = await dispatchGate();
    if (!stepsBefore) {
      bScans.forEach((scan, i) => { slots[i] = { id: scan.id, class: scan.class, command: scan.command, status: "not-run", code: "STEPS_BEFORE_COMPILE_FAILED", detail: "the compile stage's steps before the app compile (sidecar builds, web-build, windows-identity, staging) did not succeed; nothing in this pass was sent" }; });
    } else if (classBCacheDecision?.mismatches.length) {
      bScans.forEach((scan, i) => { slots[i] = { id: scan.id, class: scan.class, command: scan.command, status: "not-run", code: "CLASS_B_CACHE_DISAGREEMENT", detail: "Class B cache admission refused before dispatch" }; });
    } else if (brokerHost) {
      await scheduleBrokerHostClassB({
        scans: bScans, lanes, localJobs: bJobs, carried: (scan) => isBrokerScheduledScan(scan, carriedCtx), pipeline: options.classBPipeline ?? 1,
        stopBeforeTests: fastDiagFailed, onAllStarted: options.onClassBSent ?? null,
        run: async (i) => { try { slots[i] = await runB(i); } catch (error) { slots[i] = failedRow(i, error); } },
      });
      if (fastDiagFailed()) skipTestsAfterFastDiag();
    } else {
      await drain([...lanes.compile]);
      await drain([...lanes.doc]);
      if (fastDiagFailed()) skipTestsAfterFastDiag();
      else await drain([...lanes.tests]);
    }
    if (lanes.quiet.length) {
      for (const i of lanes.quiet) {
        if (!stepsBefore) continue;
        if (classAFailed || classBBlocked || fastDiagFailed() || classBCacheDecision?.mismatches.length || signal?.aborted) {
          slots[i] = { id: bScans[i].id, class: bScans[i].class, command: bScans[i].command, tool: bScans[i].tool ?? null, toolVersion: null, status: "not-run", ...(fastDiagFailed() ? { code: "SKIPPED_FAST_DIAG_FAILED" } : {}), detail: signal?.aborted ? "cancelled" : classAFailed ? "class A is red; nothing in class B starts" : fastDiagFailed() ? "skipped because clippy/doc failed" : "class B is blocked" };
          continue;
        }
        let lease = null;
        if (quietLane) { try { lease = (await quietLane.acquire({ ttlMs: QUIET_LEASE_MAX_MS })) ?? null; } catch { lease = null; } }
        if (!lease && options.requireQuietLease) {
          slots[i] = { id: bScans[i].id, class: bScans[i].class, command: bScans[i].command, tool: bScans[i].tool ?? null, toolVersion: null, status: "fail", code: "QUIET_LEASE_UNAVAILABLE", detail: "the broker's quiet lease could not be held; this conflict-prone suite does not run alongside other jobs on a managed host. Run again when the broker can grant the lease." };
          continue;
        }
        try { slots[i] = await runOne({ ...bScans[i], timeoutMs: Math.min(scanTimeoutMs(bScans[i], options), QUIET_SCAN_MAX_MS) }, lease?.env ?? null); } finally {
          if (lease && typeof quietLane.release === "function") { try { await quietLane.release(lease.id); } catch {  } }
        }
      }
    }
    results.push(...slots);
    if (classBCacheDecision) await Promise.all([...admittedB.values()].map((item) => item.scan.return()));
  }

  function prepareAdvisory(s) {
    const key = s.advisoryPin.commit;
    if (!advisoryDbs.has(key)) {
      try {
        const ensure = deps.ensureAdvisoryDb ?? ensureAdvisoryDb;
        advisoryDbs.set(key, { dir: ensure({ cacheRoot: deps.advisoryCacheRoot ?? advisoryCacheRoot({ env: deps.env, platform: deps.platform }), pin: s.advisoryPin }) });
      } catch (e) { advisoryDbs.set(key, { error: e }); }
    }
    const db = advisoryDbs.get(key);
    if (db.error) throw db.error;
    if (s.advisoryDb !== "deny") return { dbDir: db.dir };
    const prepare = deps.prepareDenyOverlay ?? prepareDenyOverlay;
    let denyToml = "";
    try { denyToml = deps.readFile(path.join(rootDir(s.root), s.cwd ?? "", "deny.toml")); } catch {
      denyToml = deps.defaultDenyToml ?? fs.readFileSync(new URL("./deny-default.toml", import.meta.url), "utf8");
    }
    const overlay = prepare({ denyToml, dbDir: db.dir, pin: s.advisoryPin, tmpRoot });
    return { dbDir: db.dir, configPath: overlay.configPath, cleanup: overlay.cleanup };
  }

  function classAFingerprint(s, key, failureKey, keyParts, problem, uncacheableReason = null) {
    let featureContext = null;
    const retainedSourceEligible = !s.coverageKey && !s.provesPublisher && !Array.isArray(s.batchable?.features);
    if (s.class === SCAN_CLASS.B && s.batchable && retainedSourceEligible && Array.isArray(s.args)) {
      const cwd = s.cwd ?? ".";
      const crate = s.batchable.crate;
      const fcKey = `${cwd}\0${crate}`;
      if (!featureContextInputs.has(fcKey)) featureContextInputs.set(fcKey, crateFeatureContextDigest(path.join(contentRoot, cwd), crate, { env: deps.env, memo: workspaceFeatureMemo }));
      const prefix = s.args[0] === "cargo" ? 1 : 0;
      const { rest } = stripSelectors(s.args.slice(prefix));
      featureContext = { cwd, inputs: featureContextInputs.get(fcKey), toolVersion: toolVersions[s.tool] ?? null, selection: { rest, crate, target: s.batchable.target ?? null } };
    }
    return Object.freeze({ id: s.id, key, failureKey, command: keyParts?.raw.command ?? s.command ?? null, inputs: keyParts?.raw.inputs ?? null, toolVersion: keyParts?.raw.toolVersion ?? null, environment: keyParts?.env ?? null, retainedSourceEligible, featureContext, ...(problem ? { problem } : {}), ...(uncacheableReason ? { uncacheableReason } : {}) });
  }
  function cacheEntryIdentity(entry) { return entry === null || entry === undefined ? null : sha256(canonicalJson(entry)); }
  function retainedReceiptValid(evidence) {
    if (typeof evidence?.receiptPath !== "string" || !path.isAbsolute(evidence.receiptPath) || typeof evidence.requestId !== "string" || !/^[0-9a-f]{64}$/.test(evidence.receiptSha256 ?? "")) return false;
    try {
      const bytes = fs.readFileSync(evidence.receiptPath);
      if (sha256(bytes) !== evidence.receiptSha256) return false;
      const receipt = JSON.parse(bytes.toString("utf8"));
      return receipt?.id === evidence.requestId && receipt.provenance?.payload?.jobId === evidence.requestId && Boolean(receipt.provenance.signature);
    } catch { return false; }
  }
  function cacheReadOutcome(key) { return cache.readOutcome?.(key) ?? { entry: cache.read(key), issue: null }; }
  function readRowCache(key, admission) {
    if (!key) return null;
    if (!admission) return cache.read(key);
    const { entry, issue } = cacheReadOutcome(key);
    admission.observed.set(key, { identity: cacheEntryIdentity(entry), issue });
    return entry;
  }
  function classAObservation(s, key, failureKey, cached, admission, hadEntry = false) {
    if (cached) return { id: s.id, actual: "hit", status: cached.status, key: cached.failureCached ? failureKey : key };
    if (!key) return { id: s.id, actual: "uncacheable" };
    const issues = [...admission.observed.values()].map((seen) => seen.issue).filter((issue) => issue && !issue.startsWith("expected entry absent"));
    return { id: s.id, actual: "run", key, reason: issues[0] ?? (hadEntry ? "entry failed validation" : "expected entry absent; removal cause unknown") };
  }
  function storeScanOutcome(key, row, admission) {
    cache.write(key, row);
    if (admission) {
      const stored = cache.read(key);
      admission.stored = stored?.key === key && cacheEntryIdentity(stored.row) === cacheEntryIdentity(JSON.parse(JSON.stringify(row)));
      if (!admission.stored) {
        if (!admission.decision) classAFailed = true;
        (admission.decision ?? classACacheDecision).mismatches.push({ id: row.id, key, expected: "retained", actual: "unavailable", reason: "reusable outcome could not be verified after writing the cache entry" });
      }
    }
  }
  function markScanDispatch(s, row, admission) {
    if (!admission) return;
    const decision = admission.decision ?? classACacheDecision;
    decision.dispatchedRows.push(...(admission.members ? admission.members.map((i) => bScans[i].id) : [s.id]));
    row.dispatched = true;
  }
  async function admitClassACache() {
    const decision = classACacheDecision;
    const stage = await Promise.all(aScans.map(async (s) => {
      const admission = { owned: { cargoReadTarget: null }, timing: { invocationId: crypto.randomUUID(), elapsedMs: null, cacheLookupMs: null, executionMs: null }, started: performance.now(), observed: new Map() };
      const scan = s.kind === "test" && s.quiet === true ? { ...s, timeoutMs: Math.min(scanTimeoutMs(s, options), QUIET_SCAN_MAX_MS) } : s;
      admission.scan = scanRowIn(scan, null, admission.owned, admission.timing, admission);
      const first = await admission.scan.next();
      admission.fingerprint = first.done ? classAFingerprint(s, null, null, null, first.value.detail ?? "row not available") : first.value;
      return admission;
    }));
    decision.fingerprints = Object.freeze(stage.map((item) => item.fingerprint));
    const mismatch = (id, expected, actual, reason, details = {}) => decision.mismatches.push({ id, expected, actual, reason, ...details });
    const forecasts = new Map();
    try {
      const supplied = await options.classACacheForecast(decision.fingerprints);
      if (!Array.isArray(supplied)) throw new TypeError("expected an array of row forecasts");
      for (const entry of supplied) {
        if (typeof entry?.id !== "string" || !["hit", "run", "uncacheable"].includes(entry.expected) || (entry.status !== undefined && !["pass", "fail"].includes(entry.status))) {
          mismatch(entry?.id ?? "class-a", null, null, "invalid forecast row");
        } else if (forecasts.has(entry.id)) {
          mismatch(entry.id, entry.expected, null, "duplicate forecast row");
        } else forecasts.set(entry.id, Object.freeze({ ...entry }));
      }
    } catch (error) { mismatch("class-a", null, null, String(error?.message ?? error)); }
    decision.forecast = Object.freeze([...forecasts.values()]);
    if (!stage.length) mismatch("class-a", null, null, "Class A stage selected no scan rows");
    const identities = new Set();
    for (const item of stage) {
      const { id, problem } = item.fingerprint;
      if (identities.has(id)) mismatch(id, forecasts.get(id)?.expected, null, "duplicate planned row");
      identities.add(id);
      if (!forecasts.has(id)) mismatch(id, null, null, "missing forecast row");
      if (problem) mismatch(id, forecasts.get(id)?.expected, "blocked", problem);
    }
    for (const entry of decision.forecast) if (!identities.has(entry.id)) mismatch(entry.id, entry.expected, null, "unexpected forecast row");
    if (!decision.mismatches.length) {
      for (const item of stage) {
        const { id } = item.fingerprint;
        const lookup = await item.scan.next();
        const actual = lookup.done ? { id, actual: "blocked", reason: lookup.value.detail ?? "lookup did not complete" } : lookup.value;
        item.isHit = actual.actual === "hit";
        decision.actual.push(actual);
        const disagreement = classACacheMismatch(forecasts.get(id), actual, item.fingerprint);
        if (disagreement) decision.mismatches.push(disagreement);
      }
      if (!decision.mismatches.length) for (const item of stage) {
        const { id } = item.fingerprint;
        for (const [key, observed] of item.observed) {
          const current = cacheReadOutcome(key);
          if (cacheEntryIdentity(current.entry) !== observed.identity || current.issue !== observed.issue) mismatch(id, forecasts.get(id).expected, "blocked", "cache entry changed between lookup and dispatch", { key, storeIssue: current.issue });
        }
      }
      if (!decision.mismatches.length) {
        const changes = new Map();
        for (const [command, binding] of admissionToolFiles) {
          try { if (commandStat(command) !== binding.stat) changes.set(command, `${command} changed between fingerprint and dispatch`); }
          catch (error) { changes.set(command, String(error?.message ?? error)); }
        }
        for (const trust of admissionTrusts.values()) {
          if (!trust.ok) continue;
          const changed = trustedScanToolProblem(trust.identity, { ops: options.toolOps });
          if (changed) changes.set(trust.identity.path, changed.detail);
        }
        if (pnpmIdentity) {
          try { if (currentPnpmIdentity().digest !== pnpmIdentity.digest) changes.set("pnpm", "pnpm changed between fingerprint and dispatch"); }
          catch (error) { changes.set("pnpm", String(error?.message ?? error)); }
        }
        for (const item of stage) for (const command of item.toolCommands ?? []) {
          if (changes.has(command)) mismatch(item.fingerprint.id, forecasts.get(item.fingerprint.id).expected, "blocked", changes.get(command));
        }
      }
    }
    if (decision.mismatches.length) {
      await Promise.all(stage.map((item) => item.scan.return()));
      return;
    }
    for (const item of stage) admittedA.set(item.fingerprint.id, item);
  }
  async function scanRow(s, extraEnv = null) {
    const admitted = s.class === SCAN_CLASS.A ? admittedA.get(s.id) : admittedB.get(s.id);
    if (s.class === SCAN_CLASS.B && classBCacheDecision && !admitted && !classAFailed && !classBBlocked && !signal?.aborted) {
      classBCacheDecision.mismatches.push({ id: s.id, expected: "forecast invocation", actual: "unplanned invocation", reason: "Class B invocation was not admitted before dispatch" });
      return { id: s.id, class: s.class, command: s.command, status: "not-run", code: "CLASS_B_CACHE_DISAGREEMENT", detail: "Class B invocation was not admitted before dispatch" };
    }
    if (admitted) {
      try {
        const finished = await admitted.scan.next(extraEnv);
        const row = finished.value;
        const { key, failureKey } = admitted.fingerprint;
        if (row.cached || admitted.stored) {
          const decision = admitted.decision ?? classACacheDecision;
          for (const id of admitted.members ? admitted.members.map((i) => bScans[i].id) : [s.id]) {
            let source = admitted.source;
            if (!source && admitted.members?.length > 1 && row.status === "pass") {
              const stored = cache.read(key);
              const member = decision.memberFingerprints.find((entry) => entry.id === id);
              const signed = row.seam !== true || retainedReceiptValid(stored?.row?.snapshotEvidence);
              const memberCrate = bScans.find((scan) => scan.id === id)?.batchable?.crate;
              if (!admitted.invocationScan.coverageKey && !admitted.invocationScan.provesPublisher && member?.retainedSourceEligible && member.featureContext && member.key && signed && usableStoredPass(stored, admitted.invocationScan, { cacheKey: key, viaSeam: row.seam === true })) source = { schema: "rightkit.retained-invocation/2", key, rowDigest: cacheEntryIdentity(stored.row), command: admitted.invocationScan.command, memberKey: member.key, memberCrate, featureContext: member.featureContext, scan: admitted.invocationScan };
            }
            const entry = { id, key: row.status === "fail" ? failureKey : key, status: row.status, ...(source ? { source } : {}) };
            decision.retained.push(entry);
            if (decision === classBCacheDecision && admitted.stored && !row.cached) {
              try { options.onClassBStored?.({ decision, entry }); } catch {  }
            }
            // Class A records each stored row as it is stored too: a run killed between storing a result and the end of its stage would
            // otherwise leave a pass the next run's forecast does not know, and that run stops on it (AA19; Dell 2026-12-02, Pulse 802352a85).
            if (decision === classACacheDecision && admitted.stored && !row.cached) {
              try { options.onClassAStored?.({ decision, entry }); } catch {  }
            }
          }
        }
        const out = { ...row, timing: { ...admitted.timing, elapsedMs: performance.now() - admitted.started } };
        settle(s.id, out);
        return out;
      } finally {
        if (admitted.owned.cargoReadTarget) fs.rmSync(admitted.owned.cargoReadTarget, { recursive: true, force: true });
      }
    }
    const started = performance.now();
    const timing = { invocationId: crypto.randomUUID(), elapsedMs: null, cacheLookupMs: null, executionMs: null };
    const owned = { cargoReadTarget: null };
    try {
      const { value: row } = await scanRowIn(s, extraEnv, owned, timing).next();
      const out = { ...row, timing: { ...timing, elapsedMs: performance.now() - started } };
      if (out.lookupMiss === undefined) settle(s.id, out);
      return out;
    } finally { if (owned.cargoReadTarget) fs.rmSync(owned.cargoReadTarget, { recursive: true, force: true }); }
  }
  async function* scanRowIn(s, extraEnv, owned, timing, admission = null) {
    const row = { id: s.id, class: s.class, command: s.command, tool: s.tool ?? null, toolVersion: null, status: "fail" };
    const scanStartedAt = Date.now();
    if (s.class === SCAN_CLASS.B && classBBlocked) {
      return { ...row, status: "not-run", code: "CLASS_A_REQUIRED", detail: "class B refused: class A did not run in this call and no valid prior class A evidence for the same scan set was supplied" };
    }
    if (s.class === SCAN_CLASS.B && classAFailed) {
      return { ...row, status: "not-run", detail: "a class A scan failed; class B starts only after class A passes" };
    }
    let status = "pass"; let detail = ""; let code; let advice;
    if (s.deferred) {
      if (s.class === SCAN_CLASS.A) classAFailed = true;
      return { ...row, status: "deferred", detail: s.deferred };
    }
    try {
      let internalKey = null; let internalFailKey = null; let internalIndex = null;
      if (s.internal && cache && CACHEABLE_INTERNAL.has(s.internal) && typeof CHECKER_IDENTITY === "string") {
        try {
          const digest = cache.digest(s, {});
          if (digest) {
            const ruleIdentity = INTERNAL_RULES_SCHEMA;
            internalKey = scanCacheKey({ id: s.id, command: s.command ?? `internal:${s.internal}`, toolVersion: ruleIdentity, env: {}, inheritedEnv: inheritedEnvDigest({}), digest });
            internalIndex = { key: sha256(`rk-row-index/1\0${s.id}`), inputs: sha256(String(digest)), env: ruleIdentity, raw: { command: s.command ?? `internal:${s.internal}`, inputs: String(digest), toolVersion: ruleIdentity, env: {}, inherited: null } };
            if (!FAILURE_UNCACHEABLE_INTERNAL.has(s.internal)) internalFailKey = scanCacheKey({ id: s.id, command: `${s.command ?? `internal:${s.internal}`} ;; ${FAILURE_KEY_SCHEMA}`, toolVersion: ruleIdentity, env: {}, inheritedEnv: inheritedEnvDigest({}), digest });
          }
        } catch (error) { internalKey = null; internalFailKey = null; row.cacheKeyError = String(error?.message ?? error).slice(0, 300); }
      }
      if (s.internal) {
        if (admission) {
          const uncacheableReason = !internalKey ? cache?.uncacheableReason?.(s) ?? (!CACHEABLE_INTERNAL.has(s.internal) ? "internal rule is not eligible for reuse" : null) : null;
          const problem = row.cacheKeyError ?? (!internalKey && !uncacheableReason ? "internal rule input or identity unavailable" : null);
          yield classAFingerprint(s, internalKey, internalFailKey, internalIndex, problem, uncacheableReason);
        }
        const hit = readRowCache(internalKey, admission);
        if (internalIndex) {
          const idx = cache.read(internalIndex.key)?.row ?? null;
          row.cacheMiss = { kind: !idx ? "new" : idx.inputs === internalIndex.inputs && idx.env === internalIndex.env ? "unchanged" : "changed", ...(idx ? { last: idx.at ?? null } : {}), ...(idx?.raw ? { why: explainKeyChange(idx.raw, internalIndex.raw) } : {}), now: { inputs: internalIndex.raw.inputs.slice(0, 4000) } };
          row.rowIndex = { key: internalIndex.key, inputs: internalIndex.inputs, env: internalIndex.env, raw: internalIndex.raw };
        }
        const command = s.command ?? `internal:${s.internal}`;
        const passHit = hit?.key === internalKey && hit.row?.status === "pass" && hit.row.id === s.id && hit.row.command === command;
        const failHit = passHit ? null : readRowCache(internalFailKey, admission);
        let cached = null;
        if (passHit) cached = { ...row, status: "pass", cached: true, detail: `cached ${String(hit.at ?? "").slice(0, 10) || "earlier"}` };
        else if (failHit?.key === internalFailKey && failHit.row?.status === "fail" && failHit.row.id === s.id && failHit.row.command === command && typeof failHit.row.detail === "string" && failHit.row.detail !== "") cached = { ...row, status: "fail", cached: true, failureCached: true, detail: failHit.row.detail };
        if (admission) extraEnv = yield classAObservation(s, internalKey, internalFailKey, cached, admission, Boolean(hit || failHit));
        if (cached) { cacheHits.push(s.id); return cached; }
      }
      if (options.cacheLookupOnly && s.internal) return { ...row, status: "not-run", lookupMiss: Boolean(internalKey), detail: internalKey ? "would miss the cache" : "has no cache key" };
      if (s.internal) {
        markScanDispatch(s, row, admission);
        const out = s.internal === "swift-typecheck" ? { code: "RK_NATIVE_ALLOWANCE_REQUIRED", detail: "obsolete Class A Swift build row; regenerate the plan for Class B" } : await INTERNAL[s.internal](s, ctx);
        if (out && out.missing) { status = "fail"; code = "TOOL_MISSING"; detail = out.missing; }
        else if (out && !Array.isArray(out) && out.code) { status = "fail"; code = out.code; detail = out.detail; }
        else if (out && !Array.isArray(out) && typeof out.advice === "string") { advice = out.advice; }
        else if (out.length) { status = "fail"; detail = out.join("; "); }
        if (status === "pass" && internalKey && !advice && !signal?.aborted && internalIndex) cache.write(internalIndex.key, { id: s.id, inputs: internalIndex.inputs, env: internalIndex.env, raw: internalIndex.raw, at: new Date().toISOString() });
        if (status === "pass" && internalKey && !advice && !signal?.aborted) storeScanOutcome(internalKey, { id: s.id, class: s.class, command: s.command ?? `internal:${s.internal}`, tool: null, toolVersion: CHECKER_IDENTITY, status: "pass" }, admission);
        else if (status === "fail" && !code && internalFailKey && Array.isArray(out) && out.length && !signal?.aborted) storeScanOutcome(internalFailKey, { id: s.id, class: s.class, command: s.command ?? `internal:${s.internal}`, tool: null, toolVersion: CHECKER_IDENTITY, status: "fail", detail }, admission);
      } else {
        const scanDir = path.join(rootDir(s.root), s.cwd ?? "");
        const metadata = s.id === "cargo-metadata" || s.id.startsWith("cargo-metadata:");
        let probeAt = scanDir;
        if (s.class !== SCAN_CLASS.A && cargoLiveRoot && s.root !== "cargoLive" && (s.tool === "rustright" || s.tool === "cargo")) {
          const counterpart = path.join(cargoLiveRoot, s.cwd ?? "");
          let isDir = false; try { isDir = fs.statSync(counterpart).isDirectory(); } catch { isDir = false; }
          probeAt = isDir ? counterpart : cargoLiveRoot;
        }
        // The run-script size is read from the committed files, so it is judged before the tool is looked for:
        // a host without actionlint still names an oversized step (orthic#36 proposal 75).
        const oversized = runScriptLimitProblem(s, ctx);
        const p = await probe(s.tool, probeAt);
        row.toolVersion = p.ok ? p.version : null;
        const advisoryTool = s.advisoryDb === "deny" ? "cargo-deny" : s.advisoryDb === "audit" ? "cargo-audit" : null;
        const trusts = advisoryTool ? [advisoryTool] : [];
        const identities = []; if (p.identity) identities.push(p.identity);
        let missingDep = null; let depVersionProblem = null; let depTrust = null; const depVersions = [];
        for (const dep of [...(s.requires ?? []), ...trusts]) {
          const d = await probe(dep, scanDir);
          if (!d.ok) { if (d.code && d.code !== "TOOL_MISSING") depTrust = { code: d.code, why: d.why, dep }; else missingDep = `${dep} (${d.why})`; break; }
          if (d.pinProblem) { depVersionProblem = d.pinProblem; break; }
          depVersions.push(d.identity ? `${d.version}@${d.identity.sha256}` : d.version);
          if (d.identity) identities.push(d.identity);
        }
        if (identities.length) row.identities = identities.map((i) => ({ tool: i.tool, path: i.path, sha256: i.sha256, version: i.version, source: i.source }));
        if (oversized) { status = "fail"; code = "RUN_SCRIPT_TOO_LARGE"; detail = oversized; }
        else if (!p.ok) { status = "fail"; code = p.code ?? "TOOL_MISSING"; detail = p.code && p.code !== "TOOL_MISSING" ? `${p.code}: ${p.why}` : `required tool ${s.tool} is missing or not runnable (${p.why}); a required scan is never skipped`; }
        else if (p.pinProblem) { status = "fail"; code = "TOOL_VERSION"; detail = `TOOL_VERSION: ${p.pinProblem} (at ${p.command})`; }
        else if (depTrust) { status = "fail"; code = depTrust.code; detail = `${depTrust.code}: ${s.tool} needs ${depTrust.dep}: ${depTrust.why}`; }
        else if (missingDep) { status = "fail"; code = "TOOL_MISSING"; detail = `${s.tool} needs ${missingDep}, which is missing or not runnable; without it the scan would pass unchecked, so it fails`; }
        else if (depVersionProblem) { status = "fail"; code = "TOOL_VERSION"; detail = `TOOL_VERSION: ${s.tool} runs ${depVersionProblem}`; }
        else {
          let cacheKey = null; let failKey = null; let ledgerProblem = false; let keyParts = null;
          const carriedScan = isBrokerCarriedScan(s, carriedCtx);
          const viaSeam = Boolean(deps.gateSeam) && s.class === SCAN_CLASS.B && s.root === "cargoLive" && (s.tool === "rustright" || s.tool === "cargo" || (s.tool === "swift" && carriedScan));
          if (viaSeam) row.seam = true;
          if (s.tool === "swift" && s.args[0] === "build" && !viaSeam) return { ...row, status: "fail", code: "RK_NATIVE_ALLOWANCE_REQUIRED", detail: `${s.id}: Swift compilation requires the resource-controlled broker route; no compiler started` };
          const cacheStarted = performance.now();
          const observedBinding = admission ? observedCommand(s.tool, p.command) : null;
          if (observedBinding && s.class === SCAN_CLASS.B) commandIdentity(observedBinding);
          const observed = s.class === SCAN_CLASS.A ? observedBinding : null;
          if (admission) {
            admission.toolCommands = [...identities.map((identity) => identity.path), ...(observedBinding ? [observedBinding] : []), ...(s.tool === "pnpm" ? ["pnpm"] : [])];
            if (s.class === SCAN_CLASS.B) admission.toolIdentities = identities;
          }
          if (cache) {
            try {
              const nodeSentinel = options.cargoSentinel && !Object.hasOwn(s.env ?? {}, "CARGO_TARGET_DIR") ? path.join(options.cargoSentinel, sha256(s.id).slice(0, 16)) : null;
              const nodeEnv = { ...deps.env, ...(nodeSentinel ? { CARGO_TARGET_DIR: nodeSentinel, CARGO_BUILD_TARGET_DIR: nodeSentinel } : {}), ...s.env, ...(extraEnv ?? {}), ...(cargoLedger ? { [SCAN_TOKEN_ENV]: scanTokenOf(s.id) } : {}) };
              const digest = cache.digest(s, { childEnv: nodeEnv, cwd: scanDir, command: p.command, shimProof: options.nodeCheckShimContext ?? null });
              const bytes = p.identity?.sha256 ?? (observed ? commandIdentity(observed) : s.tool === "pnpm" && admission ? pnpmIdentity?.digest : null);
              const toolVersion = s.tool === "rustright" ? [p.version, BROKER_PROTOCOL_KEY_PART, ...depVersions].join(" + ") : [bytes ? `${p.version}@${bytes}` : p.version, ...depVersions].join(" + ");
              const keyEnv = (env) => (s.coverageKey ? Object.fromEntries(Object.entries(env ?? {}).filter(([k]) => buildEnvName(k) && !/^(?:RIGHTKIT_BUILD_OWNERSHIP|RK_GATE_|RIGHTKIT_CARRIED_|RIGHTKIT_CARGO_SCAN|RIGHTKIT_RUN_|RUSTRIGHT_OWNERSHIP|TMPDIR$|PWD$|OLDPWD$|SHLVL$|_$)/.test(k))) : env);
              const inherited = cache.narrowNodeCheck && /^node-check:/.test(s.id) ? sha256('node-check-child-env-in-digest/1') : inheritedEnvDigest(keyEnv(deps.env), s.tool ?? null);
              if (digest) {
                cacheKey = scanCacheKey({ id: s.id, command: keyCommand(s), toolVersion, env: keyEnv(s.env ?? {}), inheritedEnv: inherited, digest });
                keyParts = { inputs: sha256(String(digest)), env: sha256(canonicalJson({ toolVersion, env: keyEnv(s.env ?? {}), inherited })), raw: { command: s.command ?? null, inputs: String(digest), toolVersion, env: keyEnv(s.env ?? {}), inherited, inheritedShape: inheritedEnvShape(keyEnv(deps.env), s.tool ?? null) } };
                if (typeof options.failureIdentity === "string" && options.failureIdentity !== "" && (isFailureCacheableCompileId(s.id) || isRustTestRowId(s.id)) && (!s.runOutside || isRustTestRowId(s.id)) && !s.publisherRustTest && (s.tool === "rustright" || s.tool === "cargo")) failKey = scanCacheKey({ id: s.id, command: `${keyCommand({ command: s.command })} ;; ${FAILURE_KEY_SCHEMA}`, toolVersion: `${toolVersion} ;; broker-runtime ${s.tool === "rustright" ? BROKER_PROTOCOL_KEY_PART : options.failureIdentity}`, env: s.env ?? {}, inheritedEnv: inherited, digest });
              }
            } catch (error) { cacheKey = null; row.cacheKeyError = String(error?.message ?? error).slice(0, 300); }
          }
          if (admission) {
            const uncacheableReason = !cacheKey ? cache?.uncacheableReason?.(s) ?? (metadata && s.cargoWorkspaceUncacheable === true ? "Cargo discovery inputs cannot be fully bound" : /^build-helpers(:|$)/.test(s.id) ? "host trace inputs cannot be bound" : null) : null;
            const problem = row.cacheKeyError ?? (!cacheKey && !uncacheableReason ? "required scan cache input or identity unavailable" : null);
            yield classAFingerprint(s, cacheKey, failKey, keyParts, problem, uncacheableReason);
          }
          if (admission?.source) {
            const source = admission.source;
            const hit = readRowCache(source.key, admission);
            const signed = !viaSeam || retainedReceiptValid(hit?.row?.snapshotEvidence);
            if (viaSeam && signed) admission.receiptProof = hit.row.snapshotEvidence;
            const current = admission.fingerprint.memberFingerprint;
            const compatible = current?.retainedSourceEligible && current.featureContext && s.batchable?.crate === source.memberCrate && canonicalJson(current.featureContext) === canonicalJson(source.featureContext) && !source.scan.coverageKey && !source.scan.provesPublisher;
            const valid = source.schema === "rightkit.retained-invocation/2" && compatible && signed && source.memberKey === cacheKey && cacheEntryIdentity(hit?.row) === source.rowDigest && (!source.command || source.command === source.scan?.command) && typeof source.scan?.command === "string" && usableStoredPass(hit, source.scan, { cacheKey: source.key, viaSeam });
            const observation = valid ? { id: s.id, actual: "hit", status: "pass", key: source.key } : { id: s.id, actual: "run", key: source.key, reason: "retained invocation evidence absent or invalid; removal cause unknown" };
            yield observation;
            if (!valid) return { ...row, status: "not-run", code: "CLASS_B_CACHE_DISAGREEMENT", detail: observation.reason };
            if (cache && keyParts && !signal?.aborted) { try { cache.write(sha256(`rk-row-index/1\0${s.id}`), { id: s.id, inputs: keyParts.inputs, env: keyParts.env, raw: keyParts.raw, at: new Date().toISOString() }); } catch {  } }
            const member = hit.row.memberRuns?.[s.id];
            cacheHits.push(s.id);
            return { ...row, status: "pass", cached: true, batchedWith: { id: source.scan.id, units: source.scan.batch.units }, batchCommand: source.scan.command, ...(hit.row.snapshotEvidence ? { snapshotEvidence: hit.row.snapshotEvidence } : {}), ...(member ? { results: member.results, testRun: member.testRun, executableProof: member.executableProof ?? hit.row.executableProof } : hit.row.executableProof ? { executableProof: hit.row.executableProof } : {}), ...(row.seam ? { seamSettled: true } : {}), detail: `retained ${source.scan.id} (${source.key})` };
          }
          let cached = null; let found = null;
          if (cache) {
            let hit = readRowCache(cacheKey, admission);
            if (cacheKey && keyParts) {
              const rowIndexKey = sha256(`rk-row-index/1\0${s.id}`);
              const inputsDigest = keyParts.inputs;
              const envDigest = keyParts.env;
              const idx = cache.read(rowIndexKey)?.row ?? null;
              row.cacheMiss = { kind: !idx ? "new" : idx.inputs === inputsDigest && idx.env === envDigest && (!idx.raw?.command || idx.raw.command === keyParts.raw.command) ? "unchanged" : "changed", ...(idx ? { last: idx.at ?? null } : {}), ...(idx?.raw ? { why: explainKeyChange(idx.raw, keyParts.raw) } : {}), now: { inputs: keyParts.raw.inputs.slice(0, 4000), toolVersion: keyParts.raw.toolVersion, inherited: keyParts.raw.inherited } };
              row.rowIndex = { key: rowIndexKey, inputs: inputsDigest, env: envDigest, raw: keyParts.raw };
              if (!admission && hit && hit.key === cacheKey && hit.row?.status === "pass" && !options.cacheLookupOnly && !probeScans.has(s) && !idx?.raw?.inheritedShape) {
                try { cache.write(rowIndexKey, { id: s.id, inputs: inputsDigest, env: envDigest, raw: keyParts.raw, at: new Date().toISOString() }); } catch {  }
              }
              if (!(hit && hit.key === cacheKey && hit.row?.status === "pass") && idx?.raw && row.cacheMiss.kind === "changed") {
                const proof = carryOverProof(idx.raw, keyParts.raw, { entryNow: typeof cache.entryNow === "function" ? cache.entryNow : () => null });
                if (!proof.ok && proof.edited?.length && row.cacheMiss.why) row.cacheMiss.why = { ...row.cacheMiss.why, contentOnly: true, formChangesProven: proof.carried };
                if (proof.ok) {
                  const oldKey = scanCacheKey({ id: s.id, command: keyCommand(s), toolVersion: idx.raw.toolVersion, env: idx.raw.env ?? {}, inheritedEnv: idx.raw.inherited, digest: idx.raw.inputs });
                  const old = readRowCache(oldKey, admission);
                  if (usableStoredPass(old, s, { cacheKey: oldKey, viaSeam })) {
                    hit = { ...old, key: cacheKey };
                    row.carriedOver = { from: oldKey.slice(0, 16), files: proof.carried };
                    if (!admission && !options.cacheLookupOnly) { try { cache.write(cacheKey, old.row); cache.write(rowIndexKey, { id: s.id, inputs: inputsDigest, env: envDigest, raw: keyParts.raw, at: new Date().toISOString() }); } catch {  } }
                  }
                }
              }
            }
            timing.cacheLookupMs = performance.now() - cacheStarted;
            if (usableStoredPass(hit, s, { cacheKey, viaSeam })) {
              cached = { ...row, status: "pass", cached: true, detail: `cached ${String(hit.at ?? "").slice(0, 10) || "earlier"}`, ...(s.kind === "test" || s.runOutside || s.coverageKey ? { results: hit.row.results } : {}), ...(s.coverageKey ? { snapshotEvidence: hit.row.snapshotEvidence ?? null, testRun: hit.row.testRun ?? null } : s.provesPublisher ? { snapshotEvidence: hit.row.snapshotEvidence ?? null, ...(hit.row.testRun ? { testRun: hit.row.testRun } : {}) } : hit.row.testRun ? { testRun: hit.row.testRun } : {}), ...(hit.row.memberRuns ? { memberRuns: hit.row.memberRuns } : {}), ...(hit.row.executableProof ? { executableProof: hit.row.executableProof } : {}), ...(row.seam ? { seamSettled: true } : {}),
                ...(viaSeam && retainedReceiptValid(hit.row.snapshotEvidence) && typeof hit.row.snapshotEvidence.outputDir === "string" && hit.row.snapshotEvidence.outputDir ? { cachedOutputDir: hit.row.snapshotEvidence.outputDir } : {}) };
            }
            const failHit = cached ? null : readRowCache(failKey, admission);
            if (failHit && failHit.key === failKey && failHit.row?.status === "fail" && failHit.row.id === s.id && sameCommand(failHit.row.command, s) && failHit.row.code === "EXIT" && typeof failHit.row.detail === "string" && failHit.row.detail !== "") {
              cached = { ...row, ...(row.seam ? { seamSettled: true } : {}), status: "fail", code: failHit.row.code, cached: true, failureCached: true, detail: `cached failure ${String(failHit.at ?? "").slice(0, 10) || "earlier"} (same inputs, toolchain and broker runtime): ${failHit.row.detail}`, ...(failHit.row.authenticatedFailure ? { authenticatedFailure: failHit.row.authenticatedFailure } : {}), ...(failHit.row.jsonSummary ? { jsonSummary: failHit.row.jsonSummary } : {}) };
            }
            found = hit ?? failHit;
          }
          if (admission && cached?.status === "pass" && metadata) options.cargoWorkspaceFactsFor?.(s, null, found.row.cargoWorkspaceFacts ?? null);
          if (admission) extraEnv = yield classAObservation(s, cacheKey, failKey, cached, admission, Boolean(found));
          if (cached) {
            if (!admission && cached.status === "pass" && !options.cacheLookupOnly && !probeScans.has(s) && metadata) options.cargoWorkspaceFactsFor?.(s, null, found.row.cargoWorkspaceFacts ?? null);
            cacheHits.push(s.id);
            return cached;
          }
          if (options.cacheLookupOnly || probeScans.has(s)) return { ...row, status: "not-run", lookupMiss: Boolean(cacheKey), uncacheable: !cacheKey, detail: cacheKey ? "would miss the cache" : "has no cache key", ...(row.seam ? { seamSettled: true } : {}) };
          markScanDispatch(s, row, admission);
          if (s.reuseExecutables && (s.runOutside || s.e2e) && plannedIds.has(s.reuseExecutables)) {
            const reuseLimit = scanTimeoutMs(s, options);
            let base = await waitForRow(s.reuseExecutables, Math.min(reuseLimit, QUIET_SCAN_MAX_MS));
            if (row.seam) row.seamSettled = true;
            if (!base) return { ...row, status: "fail", code: "TEST_DEPENDENCY_TIMEOUT", detail: `${s.id}: its plain row ${s.reuseExecutables} did not finish within this row's limit; this row reuses that row's executables and never compiles them a second time` };
            if (base.status === "not-run") return { ...row, status: "not-run", detail: `${s.id}: its plain row ${s.reuseExecutables} did not run (${String(base.detail ?? "not run").slice(0, 300)})` };
            if (base.status !== "pass") return { ...row, status: "fail", code: "TEST_DEPENDENCY_FAILED", detail: `${s.id}: its plain row ${s.reuseExecutables} failed (${base.code ?? "fail"}); the serial run of the same executables proves nothing more` };
            if (base.cached === true && !Array.isArray(base.acceptedBinaries) && s.runOutside) {
              const proven = provenExecutables(base.executableProof, { generationRoots: viaSeam ? (deps.gateSeam.outputRoots ?? null) : null, platform: deps.platform ?? process.platform, ops: { ...TEST_RUN_OPS, ...(options.testRunOps ?? {}) } });
              if (proven.accepted) { base = { ...base, acceptedBinaries: proven.accepted }; row.reusedCachedProof = true; }
              else row.reuseFallback = `${s.reuseExecutables} was a cache hit and its stored executables cannot be reused (${proven.why}); this row compiles once on its own`;
            }
            if (s.e2e && !s.runOutside) return { ...row, status: "pass", reusedExecutablesOf: base.id, detail: `${s.id}: its compile is ${base.id}'s, ${base.cached === true ? "a cache hit of the same compile" : "compiled once in this run"} (end-to-end crate: no test runs here)`, ...(base.snapshotEvidence ? { snapshotEvidence: base.snapshotEvidence } : {}), ...(base.seam ? { seam: true, seamSettled: true } : {}) };
            if (!Array.isArray(base.acceptedBinaries) && base.cached !== true) return { ...row, status: "fail", code: "TEST_DEPENDENCY_NO_EXECUTABLES", detail: `${s.id}: its plain row ${s.reuseExecutables} passed without an executable list to reuse` };
            if (Array.isArray(base.acceptedBinaries) && !base.acceptedBinaries.length) {
              row.results = { runner: "libtest", tests: 0, pass: 0, fail: 0, skipped: 0, todo: 0, binaries: 0 }; row.testRun = { executables: [], outputTruncated: false, skipMarkers: 0 }; row.reusedExecutablesOf = base.id;
              if (base.seam) { row.seam = true; row.seamSettled = true; }
              return { ...row, status: "pass", detail: `${s.id}: ${base.id} listed no test executable; nothing to run` };
            }
            if (Array.isArray(base.acceptedBinaries)) {
              const ops = { ...TEST_RUN_OPS, ...(options.testRunOps ?? {}) };
              const ran = await runTestBinaries({ scan: s, binaries: base.acceptedBinaries, spawn: deps.spawn, env: { ...deps.env, ...s.env, ...(extraEnv ?? {}) }, limitMs: reuseLimit, signal, ops, concurrency: 1 });
              row.results = ran.results; row.testRun = { executables: ran.executables, outputTruncated: ran.executables.some((e) => e.outputTruncated), skipMarkers: ran.executables.reduce((n, e) => n + (e.skipMarkers ?? 0), 0) };
              row.reusedExecutablesOf = base.id; if (base.snapshotEvidence) row.snapshotEvidence = base.snapshotEvidence; if (base.seam) { row.seam = true; row.seamSettled = true; }
              let reuseStatus = ran.status; let reuseCode = ran.code ?? null; let reuseDetail = ran.detail ?? null;
              if (reuseStatus === "pass" && s.publisherRustTest && row.testRun.outputTruncated) { reuseStatus = "fail"; reuseCode = "TEST_OUTPUT_TRUNCATED"; reuseDetail = `${s.id}: test output was truncated; skip evidence is incomplete`; }
              if (reuseStatus === "pass" && s.publisherRustTest && !s.allowIgnored && (row.results?.skipped ?? 0) > 0) { reuseStatus = "fail"; reuseCode = "IGNORED_TESTS"; reuseDetail = `${row.results.skipped} ignored Rust test(s) require an approved reason`; }
              if (reuseStatus === "fail" && options.scanLogDir && ran.outputs?.length) {
                try { fs.mkdirSync(options.scanLogDir, { recursive: true }); const file = path.join(options.scanLogDir, `${s.id.replace(/[^A-Za-z0-9._-]+/g, "_")}.log`); fs.writeFileSync(file, `$ ${s.command ?? s.id} (executables of ${base.id}, --test-threads=1)\n${ran.outputs.map((o) => `=== test executable ${o.label} (exit ${o.exit ?? "none"}${o.signal ? `, signal ${o.signal}` : ""})\n--- stdout\n${o.stdout}\n--- stderr\n${o.stderr}\n`).join("")}`); row.log = file; reuseDetail = `${reuseDetail} (full output: ${file})`; } catch {  }
              }
              if (reuseStatus === "pass" && cacheKey && cache && !signal?.aborted && row.rowIndex) cache.write(row.rowIndex.key, { id: s.id, inputs: row.rowIndex.inputs, env: row.rowIndex.env, raw: row.rowIndex.raw, at: new Date().toISOString() });
              if (reuseStatus === "pass" && cacheKey && cache && !signal?.aborted) cache.write(cacheKey, storedPassRow(s, row));
              return { ...row, status: reuseStatus, ...(reuseCode ? { code: reuseCode } : {}), ...(reuseDetail ? { detail: reuseDetail } : {}) };
            }
            row.reuseFallback ??= `${s.reuseExecutables} was a cache hit (no executables in this run); this row compiles once on its own`;
          }
          const ledgerToken = cargoLedger ? scanTokenOf(s.id) : null;
          if (ledgerToken) claimedTokens.add(ledgerToken);
          const ledgerEnv = ledgerToken ? { [SCAN_TOKEN_ENV]: ledgerToken } : {};
          let readTargetEnv = {};
          if (s.class === SCAN_CLASS.A && s.tool === "cargo" && !cargoLedger && !options.cargoSentinel && !Object.hasOwn(s.env ?? {}, "CARGO_TARGET_DIR")) {
            try { owned.cargoReadTarget = cargoReadTargetDir({ tmpRoot: options.cargoReadTargetRoot ?? tmpRoot, roots: [contentRoot, liveRoot, cargoLiveRoot] }); }
            catch (e) { return { ...row, status: "fail", code: "CARGO_READ_TARGET", detail: `${s.id}: ${e.message}` }; }
            readTargetEnv = { CARGO_TARGET_DIR: owned.cargoReadTarget };
          }
          let advisory = null; let args = s.args;
          if (s.advisoryDb) {
            try { advisory = prepareAdvisory(s); } catch (e) { return { ...row, status: "fail", code: "ADVISORY_DB", detail: e.message }; }
            if (s.advisoryDb === "deny") {
              const at = args.indexOf("deny");
              const fetchLimit = scanTimeoutMs(s, options);
              const fetchTimer = new AbortController();
              const fetchClock = setTimeout(() => fetchTimer.abort(), fetchLimit);
              let fetched;
              try { fetched = await deps.spawn(p.command, [...args.slice(0, at), "fetch", "--locked"], { cwd: path.join(rootDir(s.root), s.cwd ?? ""), env: { ...deps.env, ...readTargetEnv, ...s.env, ...ledgerEnv }, signal: signal ? AbortSignal.any([signal, fetchTimer.signal]) : fetchTimer.signal, timeout: fetchLimit }); } finally { clearTimeout(fetchClock); }
              if (!fetched || fetched.error || fetched.status !== 0) {
                advisory.cleanup?.();
                if (signal?.aborted) return { ...row, status: "not-run", code: "CANCELLED", detail: "cancelled while running" };
                if (fetchTimer.signal.aborted || fetched?.error?.code === "ETIMEDOUT") return { ...row, status: "fail", code: "TIMEOUT", detail: `cargo fetch --locked for cargo-deny ran longer than ${Math.round(fetchLimit / 60000)} min and was killed with its process tree` };
                return { ...row, status: "fail", code: "FETCH", detail: `cargo fetch --locked for cargo-deny failed (crate sources must be local before deny): ${fetched?.error?.message ?? (tail(fetched) || `exit ${fetched?.status}`)}` };
              }
              const metadataDir = fs.mkdtempSync(path.join(tmpRoot, "rk-deny-metadata-"));
              const metadataFile = path.join(metadataDir, "metadata.json");
              const metadata = await deps.spawn(p.command, [...args.slice(0, at), ...metadataArgs({ noDeps: false })], { cwd: path.join(rootDir(s.root), s.cwd ?? ""), env: { ...deps.env, ...readTargetEnv, ...s.env, ...ledgerEnv }, stdoutFile: metadataFile, ...sig });
              if (!metadata || metadata.error || metadata.status !== 0) { fs.rmSync(metadataDir, { recursive: true, force: true }); advisory.cleanup?.(); return { ...row, status: "fail", code: "AUX_METADATA", detail: `cargo metadata for cargo-deny failed: ${metadata?.error?.message ?? (tail(metadata) || `exit ${metadata?.status}`)}` }; }
              if (!fs.existsSync(metadataFile)) fs.writeFileSync(metadataFile, String(metadata.stdout ?? ""));
              advisory.metadataPath = metadataFile;
              const overlayCleanup = advisory.cleanup;
              advisory.cleanup = () => { fs.rmSync(metadataDir, { recursive: true, force: true }); overlayCleanup?.(); };
            }
            args = args.map((a) => (a === "{advisoryDb}" ? advisory.dbDir : a === "{advisoryDenyConfig}" ? advisory.configPath : a === "{advisoryMetadata}" ? advisory.metadataPath : a));
          }
          let r;
          let tscProject = null;
          if (args.includes(TSC_PROJECT)) {
            try { tscProject = writeTscProject({ contentRoot: rootDir(s.root), packageDir: path.join(rootDir(s.root), s.cwd ?? ""), workspace: s.tscWorkspace ?? [] }); }
            catch (e) { advisory?.cleanup?.(); return { ...row, status: "fail", code: "TSC_PROJECT", detail: `${s.id}: the check project could not be built from the committed workspace: ${e.message}` }; }
            args = args.map((a) => (a === TSC_PROJECT ? tscProject.file : a));
          }
          const limitMs = scanTimeoutMs(s, options);
          const timer = new AbortController();
          const watched = carriedScan && s.class === SCAN_CLASS.B && s.quiet !== true && brokerLive !== null;
          let brokerAdmission = null; let graceTimer = null; let genRefDir = null; let clockExpired = false;
          const stopScan = () => {
            clockExpired = true;
            if (brokerAdmission) { brokerAdmission.cancelKnown().catch(() => {}); graceTimer = setTimeout(() => timer.abort(), options.brokerCancelGraceMs ?? CARRIED_CANCEL_GRACE_MS); } else timer.abort();
          };
          const runClock = createRunClock({ limitMs, onExpire: stopScan });
          const stopClock = () => { runClock.stop(); brokerAdmission?.stop(); if (graceTimer) clearTimeout(graceTimer); if (genRefDir) { fs.rmSync(genRefDir, { recursive: true, force: true }); genRefDir = null; } };
          const scanSignal = signal ? AbortSignal.any([signal, timer.signal]) : timer.signal;
          const guardEnv = s.class === SCAN_CLASS.A && (s.kind === "test" || s.executes === true) ? launchGuardEnv({ ...deps.env, ...s.env, ...(extraEnv ?? {}) }) : {};
          const finalArgs = args.map((a) => (a === "{contentRoot}" ? contentRoot : a));
          const swiftSeam = viaSeam && s.tool === "swift";
          const swiftBrokered = s.tool === "swift" && swiftSeam;
          if (swiftBrokered && finalArgs[0] === "build" && !finalArgs.some((a) => a === "--package-path" || a.startsWith("--package-path="))) finalArgs.splice(1, 0, "--package-path", ".");
          if (s.tool === "swift" && finalArgs[0] === "build" && !swiftBrokered && !finalArgs.some((a) => a === "--scratch-path" || a === "--build-path" || a.startsWith("--scratch-path=") || a.startsWith("--build-path="))) {
            try { finalArgs.push("--scratch-path", swiftScratchPath({ tmpRoot, roots: [contentRoot, liveRoot, cargoLiveRoot], id: s.id })); }
            catch (e) { stopClock(); advisory?.cleanup?.(); return { ...row, status: "fail", code: "SWIFT_SCRATCH", detail: `${s.id}: ${e.message}` }; }
          }
          let sentinel = null;
          if (!viaSeam && options.cargoSentinel && !Object.hasOwn(s.env ?? {}, "CARGO_TARGET_DIR")) {
            sentinel = path.join(options.cargoSentinel, sha256(s.id).slice(0, 16));
            fs.rmSync(sentinel, { recursive: true, force: true });
            fs.mkdirSync(sentinel, { recursive: true });
          }
          const sentinelEnv = sentinel ? { CARGO_TARGET_DIR: sentinel, CARGO_BUILD_TARGET_DIR: sentinel } : {};
          const seamSpawnEnv = (composed) => { if (!viaSeam) return composed; const out = { ...composed }; for (const key of Object.keys(out)) if (/^(CARGO_TARGET_DIR|CARGO_BUILD_TARGET_DIR)$/i.test(key)) delete out[key]; return out; };
          let listingDir = null; let listingFile = null; let listingText = ""; let listingCut = false;
          let testOutputs = null;
          if (s.runOutside || s.captureJson || s.e2e === true) { listingDir =fs.mkdtempSync(path.join(tmpRoot, "rk-testlist-")); listingFile = path.join(listingDir, "listing.jsonl"); }
          try {
          let seamVars = {};
          const seamSuite = !viaSeam && Boolean(deps.gateSeam) && s.class === SCAN_CLASS.B && Boolean(s.brokerCall);
          if (viaSeam || seamSuite) {
            try { seamVars = seamEnv({ commit: deps.gateSeam.commit, classA: await ensureVerdict(viaSeam ? (s.cwd ?? ".") : ".") }); }
            catch (e) { stopClock(); advisory?.cleanup?.(); return { ...row, status: "fail", code: "CLASS_A_VERDICT", detail: `${s.id}: ${e.message}` }; }
          }
          let contractTag = null;
          if (viaSeam) {
            try { contractTag = contractJobTag({ ...deps.env, ...s.env, ...(extraEnv ?? {}) }); }
            catch (e) { stopClock(); advisory?.cleanup?.(); return { ...row, status: "fail", code: "RK_CONTRACT_RUN", detail: `${s.id}: ${e.message}` }; }
            if (contractTag) seamVars = { ...seamVars, [RECEIPT_NONCE_ENV]: contractTag.nonce };
          }
          if (swiftSeam) {
            const client = toolCommand("rustright");
            try { r = await deps.spawn(client, ["run", "rightkit-swift", "--", ...finalArgs], { cwd: path.join(deps.gateSeam.snapshot, s.cwd ?? ""), env: seamSpawnEnv({ ...deps.env, ...s.env, ...(extraEnv ?? {}), ...seamVars }), signal: scanSignal, timeout: limitMs }); }
            catch (e) { r = { error: e }; } finally { stopClock(); advisory?.cleanup?.(); }
          } else {
          for (const identity of identities) {
            const swapped = trustedScanToolProblem(identity, { ops: options.toolOps });
            if (swapped) { stopClock(); advisory?.cleanup?.(); return { ...row, status: "fail", code: swapped.code, detail: `${swapped.code}: ${swapped.detail}; the scan did not run` }; }
          }
          const shellcheckIdentity = s.tool === "actionlint" ? identities.find((i) => i.tool === "shellcheck") : null;
          const spawnArgs = shellcheckIdentity ? ["-shellcheck", shellcheckIdentity.path, ...finalArgs] : finalArgs;
          const trustedDirs = trusts.map((tool) => identities.find((i) => i.tool === tool)).filter(Boolean).map((i) => path.dirname(i.path));
          const pathKey = Object.keys({ ...deps.env, ...s.env }).find((k) => k.toLowerCase() === "path") ?? "PATH";
          const scanPath = ({ ...deps.env, ...s.env })[pathKey];
          const pathSep = deps.platform === "win32" ? ";" : ":";
          const scanCargo = ({ ...deps.env, ...s.env }).CARGO;
          const wrapperBin = (cargoLedger || options.cargoSentinel) && typeof scanCargo === "string" && typeof scanPath === "string" ? (deps.platform === "win32" ? path.win32 : path.posix).dirname(scanCargo) : null;
          const wrapperFirst = wrapperBin !== null && scanPath.split(pathSep)[0] === wrapperBin;
          const trustEnv = trustedDirs.length ? { [pathKey]: (wrapperFirst ? [wrapperBin, ...trustedDirs, scanPath.slice(wrapperBin.length + 1)] : [...trustedDirs, scanPath]).filter(Boolean).join(pathSep) } : {};
          let refEnv = {};
          if (watched) {
            let refFiles;
            if (s.tool === "rustright" || s.tool === "cargo") { genRefDir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-scanreq-")); const file = path.join(genRefDir, "request.json"); refEnv = { RUSTRIGHT_REQUEST_ID_FILE: file }; refFiles = () => [file]; }
            else refFiles = () => { try { return ledgerToken && cargoLedger ? readLedger(cargoLedger.dir, ledgerToken).entries.filter((e) => e.status === "pending" && typeof e.requestRef === "string").map((e) => e.requestRef) : []; } catch { return []; } };
            brokerAdmission = watchBrokerAdmission({ clock: runClock, refFiles, live: brokerLive, poller: statusPoller });
            brokerAdmission.start();
          }
          try { r = await deps.spawn(p.command, spawnArgs, { cwd: viaSeam ? path.join(deps.gateSeam.snapshot, s.cwd ?? "") : path.join(rootDir(s.root), s.cwd ?? ""), env: seamSpawnEnv({ ...deps.env, ...sentinelEnv, ...readTargetEnv, ...s.env, ...(extraEnv ?? {}), ...(options.snapshotGitEnv && !viaSeam && s.tool !== "cargo" && s.tool !== "rustright" ? options.snapshotGitEnv : {}), ...guardEnv, ...ledgerEnv, ...refEnv, ...(carriedScan && !watched ? scanOperationEnv({ ...deps.env, ...s.env }, limitMs) : {}), ...trustEnv, ...seamVars }), signal: scanSignal, ...(listingFile ? { stdoutFile: listingFile } : {}), ...(metadata && options.cargoWorkspaceFactsFor ? { stdoutKeep: 32 * OUTPUT_KEEP } : {}), ...(watched ? {} : { timeout: limitMs }) }); } finally { stopClock(); advisory?.cleanup?.(); }
          if ((s.runOutside || s.captureJson || s.e2e === true) && r && !r.error) {
            let fromFile = false;
            try { if (fs.existsSync(listingFile) && fs.statSync(listingFile).size > 0) { listingText = fs.readFileSync(listingFile, "utf8"); fromFile = true; } } catch {  }
            if (!fromFile) { listingText = String(r.stdout ?? ""); listingCut = r.truncated === true; }
            if (s.captureJson && !listingCut) row.jsonSummary = summarizeCargoJson(listingText);
            r = { ...r, stdout: listingFailureText(listingText) };
          }
          }
          if (signal?.aborted && (!r || r.error || r.status !== 0)) return { ...row, status: "not-run", code: "CANCELLED", detail: "cancelled while running" };
          if ((clockExpired || timer.signal.aborted || r?.error?.code === "ETIMEDOUT") && (!r || r.error || r.status !== 0)) {
            const how = `was ${brokerAdmission ? "cancelled at the broker by id and stopped" : "killed"} with its process tree; a scan that does not finish fails`;
            return { ...row, status: "fail", code: "TIMEOUT", detail: `${s.id} ran longer than its ${spanText(limitMs)} run limit${runClock.queuedMs > 0 ? ` (the ${spanText(runClock.queuedMs)} it waited in the broker's queue does not count)` : ""} and ${how}` };
          }
          if (!r || r.error) { status = "fail"; code = "SPAWN_ERROR"; detail = r?.error?.message ?? "no result"; }
          else if (r.status !== 0 || r.signal) {
            const death = classifyToolDeath({ status: r.status, signal: r.signal, platform: deps.platform ?? process.platform });
            if (death) { status = "fail"; code = death.code; detail = `${s.id}: the tool ${death.detail}; this is a tool failure, not a verdict, and is not stored${tail(r) ? `\n${tail(r)}` : ""}`; }
            else if (!signal?.aborted && (isLiveScan(s.id) || isRegistryScan(s.id)) && classifyNetworkUnavailable(`${r.stdout ?? ""}\n${r.stderr ?? ""}`)) {
              const down = classifyNetworkUnavailable(`${r.stdout ?? ""}\n${r.stderr ?? ""}`);
              return { ...row, status: "not-run", code: down.code, detail: `${s.id}: ${down.detail}; this is not a verdict, is not stored, and runs again next time${tail(r) ? `\n${tail(r)}` : ""}` };
            }
            else { status = "fail"; code = "EXIT"; detail = /^swift-typecheck(?::|$)/.test(s.id) ? swiftDiagnosticProblems(r, s.cwd ?? ".").join("; ") : tail(r) || `exit ${r.status}`; }
          }
          if (sentinel) {
            let written = [];
            try { written = fs.readdirSync(sentinel); } catch (e) { written = [`(unreadable: ${e.message})`]; }
            if (written.length) { status = "fail"; code = "RK_CARGO_UNBOUND"; detail = `${s.id}: a cargo that bypassed the gate's wrapper wrote ${written.slice(0, 5).join(", ")} into the unbound sentinel ${sentinel}; with several Cargo workspaces no output directory can be inferred for it, so the scan proves nothing about where its outputs went`; }
          }
          if (ledgerToken) {
            let problems;
            try {
              const ledger = readLedger(cargoLedger.dir, ledgerToken);
              problems = [...ledger.problems];
              const seamCalls = ledger.entries.filter((e) => e.mode === "seam");
              if (!viaSeam && (seamCalls.length || (deps.gateSeam && ledger.malformed))) { row.seam = true; row.seamSettled = ledger.malformed === 0 && seamCalls.every((e) => e.settled === true); }
            } catch (e) { problems = [`the cargo ledger cannot be read (${e.message})`]; if (deps.gateSeam && !viaSeam) { row.seam = true; row.seamSettled = false; } }
            if (problems.length) {
              ledgerProblem = true;
              const text = `${s.id}: the gate's cargo ledger records ${problems.length} cargo call(s) that did not complete as a verified success: ${problems.slice(0, 5).join("; ")}`;
              if (status === "pass") { status = "fail"; code = "RK_CARGO_LEDGER"; detail = text; } else detail = `${detail ? `${detail}; ` : ""}${text}`;
            }
          }
          if (s.advisoryDb === "deny" && code !== "RK_CARGO_UNBOUND") {
            const denyError = `${r.stdout ?? ""}\n${r.stderr ?? ""}`.split(/\r?\n/).find((line) => /\[ERROR\]/.test(line));
            if (r.truncated) { status = "fail"; code = "DENY_ERROR"; detail = "cargo-deny output exceeded the kept tail, so the absence of an [ERROR] line cannot be shown"; }
            else if (denyError) { status = "fail"; code = "DENY_ERROR"; detail = `cargo-deny exited 0 but reported an error: ${denyError.trim().slice(0, 300)}`; }
          }
          if (viaSeam && !signal?.aborted) {
            const sentArgv = swiftSeam ? finalArgs : (finalArgs[0] === "cargo" ? finalArgs.slice(1) : finalArgs);
            const judged = judgeSeamOutcome({ child: r, stderr: r?.stderr ?? "", commit: deps.gateSeam.commit, tree: deps.gateSeam.tree, classA: seamVars[CLASS_A_ENV] ?? null, expect: { argv: sentArgv, cwd: path.join(deps.gateSeam.snapshot, s.cwd ?? ""), adapter: swiftSeam ? "rightkit-swift" : null } });
            if (contractTag) { try { recordContractJob(contractTag, { argv: sentArgv, cwd: path.join(deps.gateSeam.snapshot, s.cwd ?? ""), requestId: judged.evidence?.requestId ?? judged.result?.requestId ?? null, receipt: judged.evidence?.receiptPath ?? null, receiptSha256: judged.evidence?.receiptSha256 ?? null, status: r?.status ?? null }); } catch {  } }
            if (judged.evidence) row.snapshotEvidence = { receiptSha256: judged.evidence.receiptSha256, receiptPath: judged.evidence.receiptPath, requestId: judged.evidence.requestId, outputDir: judged.evidence.outputDir, targetTriple: judged.evidence.targetTriple ?? null, cargoDir: s.cwd ?? ".", seam: true, testExecutables: judged.evidence.testExecutables ?? null, testExecutablesReason: judged.evidence.testExecutablesReason ?? null, receiptStatus: judged.evidence.receiptStatus ?? null };
            row.seamSettled = seamSettled(judged);
            if (judged.status === "fail") { status = "fail"; code = judged.code; detail = `${s.id}: ${judged.detail}${/^swift-typecheck(?::|$)/.test(s.id) && r?.status !== 0 ? `; ${swiftDiagnosticProblems(r, s.cwd ?? ".").join("; ")}` : ""}`; }
          }
          } finally {
            if (tscProject) fs.rmSync(tscProject.dir, { recursive: true, force: true });
            if (listingDir) fs.rmSync(listingDir, { recursive: true, force: true });
          }
          if (s.e2e === true && !s.runOutside && status === "pass" && r && !r.error) {
            const fail = (c, d) => { status = "fail"; code = c; detail = d; };
            const listing = parseTestListing(listingText);
            const platform = deps.platform ?? process.platform;
            if (listingCut) fail("TEST_LISTING", `${s.id}: the compile listing was cut at the kept output tail, so the test executables cannot be enumerated`);
            else if (listing.buildFinished !== true) fail("TEST_LISTING", `${s.id}: the compile exited 0 but its --message-format=json listing has no successful build-finished record (${listing.buildFinished === false ? "a build-finished record said failure" : "none found"})`);
            else {
              let boundDirs = []; let generationRoots = null;
              if (viaSeam) { boundDirs = row.snapshotEvidence?.outputDir ? [row.snapshotEvidence.outputDir] : []; generationRoots = deps.gateSeam.outputRoots ?? null; }
              else boundDirs = [path.resolve(path.join(rootDir(s.root), s.cwd ?? ""), s.env?.CARGO_TARGET_DIR ?? deps.env?.CARGO_TARGET_DIR ?? "target")];
              const signedOn = viaSeam && row.snapshotEvidence && Object.hasOwn(row.snapshotEvidence, "testExecutables");
              const contained = listing.binaries.length ? containTestExecutables(listing.binaries, { boundDirs, generationRoots, platform, ops: { ...TEST_RUN_OPS, ...(options.testRunOps ?? {}) } }) : { accepted: [], problems: [] };
              const signedProblems = signedOn ? signedTestExecutableProblems(contained.accepted, row.snapshotEvidence.testExecutables, row.snapshotEvidence.testExecutablesReason, platform) : [];
              const receiptMissing = signedOn && Array.isArray(row.snapshotEvidence.testExecutables) ? row.snapshotEvidence.testExecutables.map((e) => (typeof e?.path === "string" ? e.path : typeof e?.executable === "string" ? e.executable : null)).filter(Boolean).filter((p) => { let real = p; try { real = fs.realpathSync.native(p); } catch {  } return !contained.accepted.some((b) => b.real === real || b.executable === p); }) : [];
              if (viaSeam && !signedOn) fail("TEST_EXECUTABLE_UNSIGNED", `${s.id}: the broker's receipt lists no test executables`);
              else if (contained.problems.length) fail("TEST_EXECUTABLE_OUTSIDE_OUTPUT", `${s.id}: ${contained.problems.slice(0, 5).join("; ")}; the row fails`);
              else if (signedProblems.length) fail("TEST_EXECUTABLE_UNSIGNED", `${s.id}: ${signedProblems.slice(0, 5).join("; ")}; the row fails`);
              else if (receiptMissing.length) fail("TEST_EXECUTABLE_MISSING", `${s.id}: the broker's receipt lists ${receiptMissing.length} test executable(s) cargo's listing did not yield (${receiptMissing.slice(0, 3).join(", ")}); the row fails`);
              else {
                const compileOnly = (bins) => ({ runner: "libtest", tests: 0, pass: 0, fail: 0, skipped: 0, todo: 0, binaries: bins.length });
                row.acceptedBinaries = contained.accepted; row.executableProof = executableProofOf(contained.accepted, boundDirs); row.results = compileOnly(contained.accepted);
                if (Array.isArray(s.testGroup)) row.memberRuns = Object.fromEntries(s.testGroup.map((m) => { const bins = contained.accepted.filter((b) => b.package === m.crate); return [m.id, { status: "pass", results: compileOnly(bins), detail: `${m.id}: end-to-end crate compiled with --no-run (${bins.length} test executable(s)); no test runs here`, acceptedBinaries: bins, executableProof: executableProofOf(bins, boundDirs) }]; }));
                detail = `${s.id}: end-to-end crate compiled with --no-run; ${contained.accepted.length} test executable(s) listed from cargo's --message-format=json output`;
              }
            }
          }
          if (s.runOutside && status === "pass" && r && !r.error) {
            const fail = (c, d) => { status = "fail"; code = c; detail = d; };
            const listing = parseTestListing(listingText);
            const platform = deps.platform ?? process.platform;
            if (listingCut) fail("TEST_LISTING", `${s.id}: the compile listing was cut at the kept output tail, so the test executables cannot be enumerated`);
            else if (listing.buildFinished !== true) fail("TEST_LISTING", `${s.id}: the compile exited 0 but its listing has no successful build-finished record (${listing.buildFinished === false ? "a build-finished record said failure" : "none found"})`);
            else if (listing.binaries.length === 0) {
              const signedOn = viaSeam && row.snapshotEvidence && Object.hasOwn(row.snapshotEvidence, "testExecutables");
              const signedList = signedOn ? row.snapshotEvidence.testExecutables : null;
              const zeroPlatform = deps.platform ?? process.platform;
              const unsigned = signedOn ? signedTestExecutableProblems([], signedList, row.snapshotEvidence.testExecutablesReason, zeroPlatform) : [];
              if (viaSeam && !signedOn) fail("TEST_EXECUTABLE_UNSIGNED", `${s.id}: the broker's receipt lists no test executables`);
              else if (unsigned.length) fail("TEST_EXECUTABLE_UNSIGNED", `${s.id}: ${unsigned.slice(0, 3).join("; ")}; the row fails and nothing was run`);
              else if (Array.isArray(signedList) && signedList.length) fail("TEST_EXECUTABLE_MISSING", `${s.id}: the broker's receipt lists ${signedList.length} test executable(s) and cargo's listing yielded none; the row fails and nothing was run`);
              else {
                row.results = { runner: "libtest", tests: 0, pass: 0, fail: 0, skipped: 0, todo: 0, binaries: 0 };
                row.acceptedBinaries = []; row.executableProof = executableProofOf([], []);
                if (Array.isArray(s.testGroup)) row.memberRuns = Object.fromEntries(s.testGroup.map((m) => [m.id, { status: "pass", results: { runner: "libtest", tests: 0, pass: 0, fail: 0, skipped: 0, todo: 0, binaries: 0 }, detail: `${m.id}: no test executable; end-to-end tests only, nothing to run`, acceptedBinaries: [], executableProof: executableProofOf([], []) }]));
                detail = `${s.id}: no test executable (${listing.artifacts} artifact record(s)); end-to-end tests only, nothing to run`;
              }
            } else {
              let boundDirs; let generationRoots = null;
              if (viaSeam) { boundDirs = row.snapshotEvidence?.outputDir ? [row.snapshotEvidence.outputDir] : []; generationRoots = deps.gateSeam.outputRoots ?? null; }
              else {
                const scanDir = path.join(rootDir(s.root), s.cwd ?? "");
                const target = s.env?.CARGO_TARGET_DIR ?? deps.env?.CARGO_TARGET_DIR ?? "target";
                boundDirs = [path.resolve(scanDir, target)];
              }
              const ops = { ...TEST_RUN_OPS, ...(options.testRunOps ?? {}) };
              const contained = containTestExecutables(listing.binaries, { boundDirs, generationRoots, platform, ops });
              row.acceptedBinaries = contained.accepted;
              row.executableProof = executableProofOf(contained.accepted, boundDirs);
              const signedProblems = viaSeam && row.snapshotEvidence && Object.hasOwn(row.snapshotEvidence, "testExecutables") ? signedTestExecutableProblems(contained.accepted, row.snapshotEvidence.testExecutables, row.snapshotEvidence.testExecutablesReason, platform) : [];
              const receiptMissing = viaSeam && Array.isArray(row.snapshotEvidence?.testExecutables) ? row.snapshotEvidence.testExecutables.map((e) => (typeof e?.path === "string" ? e.path : typeof e?.executable === "string" ? e.executable : null)).filter(Boolean).filter((p) => { let real = p; try { real = fs.realpathSync.native(p); } catch {  } return !contained.accepted.some((b) => b.real === real || b.executable === p); }) : [];
              if (viaSeam && !Object.hasOwn(row.snapshotEvidence ?? {}, "testExecutables")) fail("TEST_EXECUTABLE_UNSIGNED", `${s.id}: the broker's receipt lists no test executables`);
              else if (contained.problems.length) fail("TEST_EXECUTABLE_OUTSIDE_OUTPUT", `${s.id}: ${contained.problems.slice(0, 5).join("; ")}; the row fails and nothing was run`);
              else if (signedProblems.length) fail("TEST_EXECUTABLE_UNSIGNED", `${s.id}: ${signedProblems.slice(0, 5).join("; ")}; the row fails and nothing was run`);
              else if (receiptMissing.length) fail("TEST_EXECUTABLE_MISSING", `${s.id}: the broker's receipt lists ${receiptMissing.length} test executable(s) cargo's listing did not yield (${receiptMissing.slice(0, 3).join(", ")}); the row fails and nothing was run`);
              else if (Array.isArray(s.testGroup)) {
                const byCrate = new Map();
                for (const b of contained.accepted) { if (!byCrate.has(b.package)) byCrate.set(b.package, []); byCrate.get(b.package).push(b); }
                const memberRuns = {}; const list = s.testGroup; let next = 0;
                const worker = async () => {
                  while (next < list.length) {
                    const m = list[next++]; const bins = byCrate.get(m.crate) ?? [];
                    if (!bins.length) { memberRuns[m.id] = { status: "pass", results: { runner: "libtest", tests: 0, pass: 0, fail: 0, skipped: 0, todo: 0, binaries: 0 }, detail: `${m.id}: no test executable; end-to-end tests only, nothing to run`, acceptedBinaries: [], executableProof: executableProofOf([], []) }; continue; }
                    const ran = await runTestBinaries({ scan: { ...s, id: m.id }, binaries: bins, spawn: deps.spawn, env: { ...deps.env, ...s.env, ...(extraEnv ?? {}) }, limitMs, signal, ops, concurrency: 1 });
                    memberRuns[m.id] = { status: ran.status, ...(ran.code ? { code: ran.code } : {}), ...(ran.detail ? { detail: ran.detail } : {}), results: ran.results, testRun: { executables: ran.executables, outputTruncated: ran.executables.some((e) => e.outputTruncated), skipMarkers: ran.executables.reduce((n, e) => n + (e.skipMarkers ?? 0), 0) }, acceptedBinaries: bins, executableProof: executableProofOf(bins, boundDirs) };
                  }
                };
                await Promise.all(Array.from({ length: Math.max(1, Math.min(testRunConcurrency(), list.length)) }, worker));
                row.memberRuns = memberRuns;
                const bad = list.filter((m) => memberRuns[m.id]?.status !== "pass");
                if (bad.length) { status = "fail"; code = "TEST_GROUP_MEMBER_FAILED"; detail = `${bad.length} of ${list.length} member(s) failed their tests: ${bad.slice(0, 8).map((m) => m.id).join(", ")}`; }
                else row.results = { runner: "libtest", tests: list.reduce((n, m) => n + (memberRuns[m.id].results?.tests ?? 0), 0), pass: list.reduce((n, m) => n + (memberRuns[m.id].results?.pass ?? 0), 0), fail: 0, skipped: list.reduce((n, m) => n + (memberRuns[m.id].results?.skipped ?? 0), 0), todo: 0 };
              }
              else {
                const budget = s.quiet === true ? Math.max(1, Math.min(limitMs, QUIET_SCAN_MAX_MS - (Date.now() - scanStartedAt))) : limitMs;
                const ran = await runTestBinaries({ scan: s, binaries: contained.accepted, spawn: deps.spawn, env: { ...deps.env, ...s.env, ...(extraEnv ?? {}) }, limitMs: budget, signal, ops, ...(s.publisherRustTest && s.runOutside.args.includes("--test-threads=1") ? { concurrency: 1 } : {}) });
                testOutputs = ran.outputs ?? null;
                row.results = ran.results; row.testRun = { executables: ran.executables, outputTruncated: ran.executables.some((e) => e.outputTruncated), skipMarkers: ran.executables.reduce((n, e) => n + (e.skipMarkers ?? 0), 0) };
                if (s.publisherRustTest && row.testRun.outputTruncated) fail("TEST_OUTPUT_TRUNCATED", `${s.id}: test output was truncated; skip evidence is incomplete`);
                if (ran.status !== "pass") { status = ran.status; code = ran.code; detail = ran.detail; }
              }
            }
          }
          if (s.coverageKey && s.publisherPhase === "test" && !s.runOutside) {
            const output = `${r?.stdout ?? ""}\n${r?.stderr ?? ""}`.replace(/\u001b\[[0-9;?]*[ -/]*[@-~]/g, "");
            row.testRun = { outputTruncated: r?.truncated === true, skipMarkers: output.split(/\r\n|\n|\r/).filter((line) => /(?:^|[\s\]:])SKIP(?=[\s:]|$)/.test(line)).length };
            if (status === "pass" && row.testRun.outputTruncated) { status = "fail"; code = "TEST_OUTPUT_TRUNCATED"; detail = `${s.id}: test output was truncated; skip evidence is incomplete`; }
          }
          if (s.publisherRustTest && status === "pass") {
            if (!s.runOutside) {
              const counts = parseLibtestSummary(`${r?.stdout ?? ""}\n${r?.stderr ?? ""}`);
              if (counts && counts.results > 0) row.results = { runner: "libtest", tests: counts.passed + counts.failed + counts.ignored, pass: counts.passed, fail: counts.failed, skipped: counts.ignored, todo: 0 };
              else { status = "fail"; code = "NO_TEST_SUMMARY"; detail = "the Rust test command printed no recognisable libtest summary"; }
            }
            if (status === "pass" && !s.allowIgnored && (row.results?.skipped ?? 0) > 0) { status = "fail"; code = "IGNORED_TESTS"; detail = `${row.results.skipped} ignored Rust test(s) require an approved reason`; }
          }
          if (status === "fail" && options.scanLogDir && r) {
            try { fs.mkdirSync(options.scanLogDir, { recursive: true }); const file = path.join(options.scanLogDir, `${s.id.replace(/[^A-Za-z0-9._-]+/g, "_")}.log`); fs.writeFileSync(file, `$ ${s.command ?? s.id}\nexit ${r.status}\n--- ${s.runOutside ? "cargo (compile) " : ""}stdout\n${r.stdout ?? ""}\n--- ${s.runOutside ? "cargo (compile) " : ""}stderr\n${r.stderr ?? ""}\n${s.runOutside ? (testOutputs?.length ? testOutputs.map((o) => `=== test executable ${o.label} (exit ${o.exit ?? "none"}${o.signal ? `, signal ${o.signal}` : ""}) ${s.runOutside.args.join(" ")}\n--- stdout\n${o.stdout}\n--- stderr\n${o.stderr}\n`).join("") : "=== test executables: none ran (the row failed before or without running them)\n") : ""}`); row.log = file; detail = `${detail} (full output: ${file})`; } catch {  }
          }
          if (s.kind === "test" && r && !r.error && r.status === 0) {
            const counts = parseTestSummary(`${r.stdout ?? ""}\n${r.stderr ?? ""}`);
            if (counts) row.results = counts;
            else if (status === "pass" && s.checksOnly === true) row.results = { runner: "checks", tests: 0, pass: 0, fail: 0, skipped: 0, todo: 0 };
            else if (status === "pass") { status = "fail"; code = "NO_TEST_SUMMARY"; detail = "the test scan passed but printed no recognisable summary (node:test or vitest); its coverage cannot be recorded"; }
            else row.results = null;
            const problem = status === "pass" && row.results ? testResultsProblem(row.results) : null;
            if (problem) { status = "fail"; code = problem.code; detail = problem.detail; }
          }
          if (status === "fail" && failKey && !signal?.aborted && !ledgerProblem && typeof detail === "string" && detail !== "" && (code === "EXIT" && !classifyToolDeath({ status: r?.status, signal: r?.signal, platform: deps.platform ?? process.platform }) && (!carriedScan || (viaSeam && row.snapshotEvidence?.receiptStatus === "FAILED"))) && isDeterministicCompileDiagnostics(`${r?.stdout ?? ""}\n${r?.stderr ?? ""}`) && (!isRustTestRowId(s.id) || isTestCompileFailure(`${r?.stdout ?? ""}\n${r?.stderr ?? ""}`))) {
            storeScanOutcome(failKey, { id: s.id, class: s.class, command: s.command, tool: s.tool ?? null, toolVersion: row.toolVersion, status: "fail", code, detail: detail.slice(0, 6000), ...(row.authenticatedFailure ? { authenticatedFailure: row.authenticatedFailure } : {}), ...(row.jsonSummary ? { jsonSummary: row.jsonSummary } : {}) }, admission);
          }
          if (status === "pass" && !signal?.aborted) {
            if (metadata && options.cargoWorkspaceFactsFor && r?.truncated) throw new Error("Cargo workspace facts require complete metadata output");
            const facts = metadata ? options.cargoWorkspaceFactsFor?.(s, r) : null;
            if (cacheKey) {
              storeScanOutcome(cacheKey, { ...storedPassRow(s, row), ...(facts ? { cargoWorkspaceFacts: facts } : {}) }, admission);
              if (row.rowIndex) cache.write(row.rowIndex.key, { id: s.id, inputs: row.rowIndex.inputs, env: row.rowIndex.env, raw: row.rowIndex.raw, at: new Date().toISOString() });
            }
          }
        }
      }
    } catch (e) { status = "fail"; code = "SCAN_ERROR"; detail = e.message; }
    if (status === "fail" && s.class === SCAN_CLASS.A) classAFailed = true;
    return { ...row, status, ...(code ? { code } : {}), ...(detail ? { detail } : {}), ...(advice ? { advice } : {}) };
  }

  if (cargoLedger) {
    try {
      const probeProblems = readLedger(cargoLedger.dir, PROBE_LEDGER_TOKEN).problems;
      if (probeProblems.length) results.push({ id: "cargo-ledger:tool-probe", class: SCAN_CLASS.B, command: "cargo ledger", tool: null, toolVersion: null, status: "fail", code: "RK_CARGO_LEDGER", detail: `the gate's tool version probes reached the wrapper and did not complete: ${probeProblems.slice(0, 5).join("; ")}` });
    } catch {  }
    let unclaimed;
    try { unclaimed = unclaimedLedgers(cargoLedger.dir, claimedTokens); } catch (e) { unclaimed = [`unreadable (${e.message})`]; }
    if (unclaimed.length) {
      const calls = [];
      for (const token of unclaimed) { try { for (const e of readLedger(cargoLedger.dir, token).entries) calls.push(`cargo ${(e.argv ?? []).join(" ")} (${e.status}, from ${e.cwd})`.trim()); } catch {  } }
      results.push({ id: "cargo-ledger", class: SCAN_CLASS.B, command: "cargo ledger", tool: null, toolVersion: null, status: "fail", code: "RK_CARGO_LEDGER", detail: `cargo calls were filed under ${unclaimed.length} scan token(s) no scan owns (${unclaimed.slice(0, 3).join(", ")}), so they cannot be tied to a scan (${SCAN_TOKEN_ENV} was cleared, or the call came from outside every scan): ${calls.slice(0, 5).join("; ") || "unreadable"}` });
    }
  }
  const seamNotes = []; let verdictFailure = null;
  if (deps.gateSeam && classes.includes(SCAN_CLASS.A) && !classes.includes(SCAN_CLASS.B) && !classAFailed && !signal?.aborted) {
    try { seamNotes.push(`class A verdict written: ${await ensureVerdict(".")}`); } catch (e) { verdictFailure = `CLASS_A_VERDICT: class A passed but its verdict was not written: ${e.message}`; seamNotes.push(verdictFailure); }
  }
  const cancelled = signal?.aborted === true;
  for (const r of results) if (r.seam === true) { seamRunState.rows += 1; if (r.seamSettled !== true || (cancelled && r.status !== "pass")) seamRunState.unsettled += 1; }
  if (deps.gateSeam) seamRunState.open -= 1;
  const allPassed = !cancelled && verdictFailure === null && !classACacheDecision?.mismatches.length && !classBCacheDecision?.mismatches.length && results.every((r) => r.status === "pass");
  return {
    schema: SCAN_RESULT_SCHEMA, ok: allPassed, complete: allPassed, classes, checker, ...(cancelled ? { cancelled: true } : {}), ...(verdictFailure ? { verdictFailure } : {}),
    inputDigest: plan.inputDigest ?? null,
    deferred: results.filter((r) => r.status === "deferred").map((r) => r.id),
    scans: results, toolVersions, toolIdentities, cacheHits: [...cacheHits].sort(), notes: [...(plan.notes ?? []), ...batchFailureNotes, ...seamNotes, ...(cargoLedger ? [UNOBSERVED_NESTED_CARGO_NOTE] : [])],
    ...(classACacheDecision ? { classACacheDecision } : {}),
    ...(classALanes.length ? { classALanes } : {}),
    ...(classBCacheDecision ? { classBCacheDecision } : {}),
    scanSetDigest: digestScanSet(results),
    classDigests: { A: digestScanSet(results.filter((r) => r.class === "A")), B: digestScanSet(results.filter((r) => r.class === "B")) },
  };
}

export function scanFailures(result) {
  return result.scans.filter((r) => r.status !== "pass" && r.status !== "deferred").map((r) => `${r.id}${r.status === "not-run" ? " (not run)" : ""}: ${r.detail ?? r.status}`);
}

export function scanDeferrals(result) {
  return result.scans.filter((r) => r.status === "deferred").map((r) => `${r.id}: deferred, not passed (${r.detail})`);
}

function absentAtCommit(cmd, argv) {
  return /(^|[\\/])git(\.exe)?$/i.test(String(cmd)) && argv.length === 2 && argv[0] === "show" && /^[0-9a-f]{40}:[^:]+$/.test(String(argv[1]));
}

export function startsRealPrograms(spawn) {
  for (let s = spawn, n = 0; typeof s === "function" && n < 8; s = s.underlying, n += 1) if (s === defaultSpawnAsync) return true;
  return false;
}
