#!/usr/bin/env node
import { committedCargoWorkspace } from "./committed-cargo-workspace.mjs";
import { buildLaunch } from "./build-launch.mjs";
import crypto from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { locateBrokerClient, spawnBrokerClient } from "./broker-client.mjs";
import { cargoSeamCarried, runCargoAsync, runCargoSync, spawnCollect } from "./managed-cargo.mjs";
import { localBuildGranted, LOCAL_BUILD_FILE } from "./execution-policy.mjs";
import { GATE_SCHEMA, MAX_CARGO_JOBS, defaultEvidencePath, enforcePublicationGate, publishGatedTarball } from "./publication-gate.mjs";
import { runCargoPublish, runCargoReadOnly, scanCrateForSecrets } from "./publish-cargo.mjs";
import { cargoIndexUrl } from "./cargo-registry-readback.mjs";
import { refuseHostUpload } from "./host-upload-refusal.mjs";
import { pathDependencyDirs, readCargoPackage } from "./crate-graph.mjs";
import { recordPublished, stageSourceVersions, workspaceFeedOptions } from "./rightkit-sync.mjs";
import { prepareSwapHelper, SWAP_HELPER_CARGO_ARGS, SWAP_HELPER_PACKAGE } from "./swap-helper-bundle.mjs";
import { exclusionsFor, npmContentDigest } from "./pack-digest.mjs";
import { gateStateDir, requireDoorRun } from "./gate-stages.mjs";
import { doorRefusal } from "./door.mjs";
import { crateRunsOn, crossCompileEnv, crossTargetsFor, oneOutput, scopedCrossTargets } from "./cross-targets.mjs";
import { crossFeatureSets, defaultCheckFeatureSets, hostFeatureSets } from "./feature-sets.mjs";
import { testProgramEnv } from "./test-env.mjs";

export const LOCAL_OPERATOR = "agent (local-build grant)";
export const LOCAL_HOST_POLICY_REASON = "Adrian 2026-10-14 local-build grant (.rightkit-local-build.json); Windows covered by the next CI run";
export const LOCAL_WIN32_HOST_POLICY_REASON = "Adrian 2026-10-14 local-build grant (.rightkit-local-build.json); published from the Windows host, the macOS run is not part of this receipt";
export const LOCAL_LINUX_HOST_POLICY_REASON = "GATE-CONTRACT Linux direct origin (GB-29, rightkit#1341): compiled and qualified locally with no broker; the macOS and Windows qualification is the publish run's own native verify jobs";
export const LOCAL_HOST_POLICIES = Object.freeze({ darwin: "darwin-only", win32: "win32-only", linux: "linux-direct" });
const localHostPolicyReason = (platform) => (platform === "win32" ? LOCAL_WIN32_HOST_POLICY_REASON : platform === "linux" ? LOCAL_LINUX_HOST_POLICY_REASON : LOCAL_HOST_POLICY_REASON);
const STEP_TIMEOUT_MS = 30 * 60 * 1000;

export const BROKER_COMPILED_ONLY = /^rustright: compiled, ready for testing\b/m;

export function brokerTestListOf(requestId, { run = spawnSync, platform = process.platform, env = process.env, readFile } = {}) {
  const r = spawnBrokerClient(run, locateBrokerClient({ platform, env, probe: run }), ["status", requestId], { encoding: "utf8", timeout: 60_000, windowsHide: true, shell: false, maxBuffer: 64 * 1024 * 1024 }, { platform, readFile });
  if (r.error || r.status !== 0) throw new Error(`the broker cannot report job ${requestId} (rustright status failed)`);
  let doc;
  try { doc = JSON.parse(r.stdout); } catch { throw new Error(`the broker's status of job ${requestId} is not JSON`); }
  const receipt = doc?.receipt ?? doc;
  if (receipt?.id !== requestId) throw new Error(`the broker's status is not for job ${requestId}`);
  return Object.hasOwn(receipt, "testExecutables") ? { listed: true, testExecutables: receipt.testExecutables, reason: receipt.testExecutablesReason ?? null } : { listed: false };
}

export async function runCompiledTests({ unit, step, result, cwd, env, scans, readTestList = brokerTestListOf, platform = process.platform }) {
  const ds = scans ?? await import("./deterministic-scans.mjs");
  const { resolveTargetRoot } = await import("./cargo-target.mjs");
  const listing = ds.parseTestListing(`${result.stdout ?? ""}`);
  if (listing.buildFinished !== true) return { status: "fail", code: "TEST_LISTING", detail: `${unit}: the compile has no successful build-finished record`, results: null };
  if (listing.binaries.length === 0) return { status: "fail", code: "NO_TEST_EXECUTABLES", detail: `${unit}: the compile listed no test executable (${listing.artifacts} artifact record(s))`, results: null };
  const outputDir = typeof result.outputDir === "string" ? result.outputDir : resolveTargetRoot(path.join(cwd, "Cargo.toml"), { env });
  const contained = ds.containTestExecutables(listing.binaries, { boundDirs: [outputDir] });
  if (contained.problems.length) return { status: "fail", code: "TEST_EXECUTABLE_OUTSIDE_OUTPUT", detail: `${unit}: ${contained.problems.slice(0, 5).join("; ")}; nothing was run`, results: null };
  if (typeof result.requestId !== "string" || result.requestId === "") return { status: "fail", code: "TEST_EXECUTABLE_UNSIGNED", detail: `${unit}: the compile carries no broker job id, so the broker's signed test executable list cannot be read; nothing was run`, results: null };
  let signed;
  try { signed = readTestList(result.requestId, { env, platform }); }
  catch (error) { return { status: "fail", code: "TEST_EXECUTABLE_UNSIGNED", detail: `${unit}: ${error.message}; nothing was run`, results: null }; }
  const unsigned = signed.listed ? ds.signedTestExecutableProblems(contained.accepted, signed.testExecutables, signed.reason, platform) : [];
  if (unsigned.length) return { status: "fail", code: "TEST_EXECUTABLE_UNSIGNED", detail: `${unit}: ${unsigned.slice(0, 5).join("; ")}; nothing was run`, results: null };
  const sep = step.args.indexOf("--");
  const runArgs = sep >= 0 ? step.args.slice(sep + 1) : [];
  const scan = { id: `test:${unit}`, runOutside: { args: runArgs } };
  const outputs = [];
  const spawn = async (...a) => { const r = await ds.defaultSpawnAsync(...a); outputs.push(r); return r; };
  const concurrency = runArgs.includes("--test-threads=1") ? 1 : undefined;
  const ran = await ds.runTestBinaries({ scan, binaries: contained.accepted, spawn, env, limitMs: STEP_TIMEOUT_MS, ...(concurrency ? { concurrency } : {}) });
  return { ...ran, outputs };
}

export class LocalPublishError extends Error {
  constructor(message) { super(message); this.name = "LocalPublishError"; }
}
const refuse = (message) => { throw new LocalPublishError(message); };

export const STEP_FAILURE_LINES = 400;

// GC-A35: start every cargo step of a unit's plan at once, in plan order, and return the pending results by step index. Each
// result is marked handled here, so a step that fails while an earlier one is still being read is reported when it is read (or
// drained), never as an unhandled rejection.
export function submitCargoStepsAhead(steps, launch) {
  const submitted = new Map();
  for (const [index, step] of steps.entries()) {
    if (step.command !== "cargo") continue;
    let pending;
    try { pending = Promise.resolve(launch(step)); } catch (error) { pending = Promise.reject(error); }
    pending.catch(() => {});
    submitted.set(index, pending);
  }
  return submitted;
}

export function stepFailureOutput(text, limit = STEP_FAILURE_LINES) {
  const lines = [];
  for (const line of String(text ?? "").split("\n")) {
    if (line.startsWith("{\"reason\":")) {
      let record;
      try { record = JSON.parse(line); } catch { lines.push(line); continue; }
      if (record.reason === "compiler-message" && typeof record.message?.rendered === "string") lines.push(...record.message.rendered.replace(/\n$/, "").split("\n"));
      continue;
    }
    lines.push(line);
  }
  if (lines.length <= limit) return lines.join("\n");
  return `[${lines.length - limit} earlier line(s) cut]\n${lines.slice(-limit).join("\n")}`;
}

export const DEFAULT_CONCURRENCY = 4;
const MAX_CONCURRENCY = 8;
const CRATE_NAME = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
const JOBS_SUBCOMMANDS = new Set(["test", "clippy", "check", "package"]);
export const qualifyFmtArgs = (unit) => ["fmt", "-p", unit, "--check"];
export const npmPackArgs = (packDir, scratch) => ["--dir", packDir, "pack", "--pack-destination", scratch];
export const cargoPackageArgs = (unit, qualifyOnly, entry, platform) => ["package", "--locked", ...(qualifyOnly && (platform === undefined || crateRunsOn(entry, platform)) ? [] : ["--no-verify"]), "-p", unit];
export const CARGO_METADATA_ARGS = Object.freeze(["metadata", "--offline", "--format-version", "1", "--no-deps"]);
export function withCargoJobs(args, jobs) {
  return jobs !== undefined && JOBS_SUBCOMMANDS.has(args[0])
    ? [args[0], "--jobs", String(jobs), ...args.slice(1)] : args;
}

const crateList = (text, what) => {
  const names = String(text ?? "").split(",").map((name) => name.trim()).filter(Boolean);
  for (const name of names) if (!CRATE_NAME.test(name)) refuse(`${what}: invalid crate name ${JSON.stringify(name)}`);
  return names;
};

export function parseCrateLayers(text) {
  const layers = []; let current = [];
  const flush = () => { if (current.length) layers.push(current); current = []; };
  for (const raw of String(text ?? "").split(/\r?\n/)) {
    if (raw.trim().startsWith("#")) continue;
    const line = raw.replace(/\s+#.*$/, "").trim();
    if (!line) { flush(); continue; }
    if (!CRATE_NAME.test(line)) refuse(`crates file: invalid crate name ${JSON.stringify(line)}`);
    current.push(line);
  }
  flush();
  const all = layers.flat();
  const repeated = all.find((name, index) => all.indexOf(name) !== index);
  if (repeated) refuse(`crates file names ${repeated} more than once`);
  if (!all.length) refuse("crates file names no crate");
  return layers;
}

export function checkCrateLayers(layers, dependsOn) {
  const layerOf = new Map();
  layers.forEach((layer, index) => layer.forEach((name) => layerOf.set(name, index)));
  for (const [name, index] of layerOf) {
    for (const dependency of dependsOn(name)) {
      if (!layerOf.has(dependency)) continue;
      if (layerOf.get(dependency) >= index) refuse(`${name} (layer ${index + 1}) depends on ${dependency} (layer ${layerOf.get(dependency) + 1}); a dependency must be in an earlier layer`);
    }
  }
  return layers;
}

export function deriveCrateLayers(crates, dependsOn) {
  const member = new Set(crates);
  const level = new Map(); const visiting = new Set();
  const visit = (name) => {
    if (level.has(name)) return level.get(name);
    if (visiting.has(name)) refuse(`dependency cycle among the batch crates at ${name}`);
    visiting.add(name);
    const depth = Math.max(-1, ...dependsOn(name).filter((dependency) => member.has(dependency) && dependency !== name).map(visit)) + 1;
    visiting.delete(name); level.set(name, depth);
    return depth;
  };
  crates.forEach(visit);
  const layers = [];
  for (const name of crates) (layers[level.get(name)] ??= []).push(name);
  return layers;
}

export function parseLocalPublishArgs(kind, argv, cwd = process.cwd()) {
  const flag = kind === "npm" ? "--package" : "--crate";
  const batchFlags = kind === "cargo" ? ", --crates <a,b,c>, --crates-file <file>, --concurrency <n>, --allow-ignored-units <a,b>" : "";
  let unit; let workspace; let local = false; let allowIgnored = false;
  let qualifyOnly = false; let bundle; let jobsText;
  let crates; let cratesFile; let concurrency = DEFAULT_CONCURRENCY; let allowIgnoredUnits = [];
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--local") local = true;
    else if (arg === flag) unit = argv[++i];
    else if (arg === "--workspace") workspace = argv[++i];
    else if (arg === "--qualify-only") qualifyOnly = true;
    else if (arg === "--bundle") bundle = argv[++i];
    else if (arg === "--allow-ignored") allowIgnored = true;
    else if (kind === "cargo" && arg === "--crates") crates = crateList(argv[++i], "--crates");
    else if (kind === "cargo" && arg === "--crates-file") cratesFile = argv[++i];
    else if (kind === "cargo" && arg === "--concurrency") concurrency = Number(argv[++i]);
    else if (kind === "cargo" && arg === "--allow-ignored-units") allowIgnoredUnits = crateList(argv[++i], "--allow-ignored-units");
    else if (kind === "cargo" && arg === "--jobs") jobsText = argv[++i] ?? "";
    else refuse(`unknown publish ${kind} --local option: ${arg} (accepted: ${flag} <name>${batchFlags}, --workspace <dir>, --allow-ignored, --local)`);
  }
  if (!local) refuse("--local is required");
  if (!Number.isInteger(concurrency) || concurrency < 1 || concurrency > MAX_CONCURRENCY) refuse(`--concurrency must be an integer from 1 to ${MAX_CONCURRENCY}`);
  const workspaceRoot = path.resolve(workspace ?? cwd);
  if (qualifyOnly && (crates !== undefined || cratesFile !== undefined)) refuse("--qualify-only currently requires one --crate");
  if (qualifyOnly && !String(bundle ?? "").trim()) refuse("--qualify-only requires --bundle <new-directory>");
  if (bundle !== undefined && !qualifyOnly) refuse("--bundle requires --qualify-only");
  const bundleDir = bundle === undefined ? undefined : path.resolve(cwd, bundle);
  let jobs;
  if (jobsText !== undefined) {
    if (!/^[0-9]+$/.test(jobsText) || Number(jobsText) < 1 || Number(jobsText) > MAX_CARGO_JOBS) refuse(`--jobs must be an integer from 1 to ${MAX_CARGO_JOBS}`);
    if (!qualifyOnly) refuse("--jobs requires --qualify-only");
    jobs = Number(jobsText);
  }
  if (kind === "cargo" && (crates !== undefined || cratesFile !== undefined)) {
    if (unit !== undefined) refuse("--crate cannot be combined with --crates or --crates-file");
    if (crates !== undefined && cratesFile !== undefined) refuse("use --crates or --crates-file, not both");
    if (crates !== undefined && !crates.length) refuse("--crates names no crate");
    if (cratesFile !== undefined && !String(cratesFile ?? "").trim()) refuse("--crates-file needs a file");
    const repeated = crates?.find((name, index) => crates.indexOf(name) !== index);
    if (repeated) refuse(`--crates names ${repeated} more than once`);
    return { kind, unit: undefined, allowIgnored, allowIgnoredUnits, workspaceRoot, concurrency, batch: { crates, file: cratesFile === undefined ? undefined : path.resolve(cwd, cratesFile) } };
  }
  if (kind === "npm" && !/^@rightkit\/[a-z0-9-]+$/.test(unit ?? "")) refuse("publish npm --local requires --package @rightkit/<name>");
  if (kind === "cargo" && !CRATE_NAME.test(unit ?? "")) refuse("publish cargo --local requires --crate <name> (or --crates / --crates-file)");
  return { kind, unit, allowIgnored, allowIgnoredUnits, workspaceRoot, concurrency, batch: undefined, ...(qualifyOnly ? { qualifyOnly, bundleDir } : {}), ...(jobs === undefined ? {} : { jobs }) };
}

function defaultGit(args, cwd) {
  const result = spawnSync("git", args, { cwd, encoding: "utf8", windowsHide: true });
  if (result.error || result.status !== 0) return null;
  return (result.stdout ?? "").trim();
}

const defaultReadJson = (file) => { try { return JSON.parse(fs.readFileSync(file, "utf8")); } catch { return null; } };

async function defaultRegistryHas({ kind, name, version }) {
  if (kind === "npm") {
    const args = ["view", `${name}@${version}`, "version", "--prefer-online", "--registry", "https://registry.npmjs.org/"];
    const view = process.platform === "win32"
      ? spawnSync(process.env.ComSpec || "cmd.exe", ["/d", "/s", "/c", "npm", ...args], { encoding: "utf8", windowsHide: true })
      : spawnSync("npm", args, { encoding: "utf8", windowsHide: true });
    const out = `${view.stdout ?? ""}${view.stderr ?? ""}`;
    if (!view.error && view.status === 0) return (view.stdout ?? "").trim() === version;
    if (/E404|404 Not Found/i.test(out)) return false;
    throw new Error(`cannot read the npm registry for ${name}@${version}: ${out.trim().slice(0, 200)}`);
  }
  const response = await fetch(cargoIndexUrl(name), { headers: { Accept: "text/plain", "Cache-Control": "no-cache", "User-Agent": "rightkit-release" }, redirect: "error", signal: AbortSignal.timeout(30_000) });
  if (response.status === 404) return false;
  if (!response.ok) throw new Error(`crates.io index answered ${response.status} for ${name}`);
  return (await response.text()).split(/\r?\n/).filter((line) => line.trim()).some((line) => { try { return JSON.parse(line).vers === version; } catch { return false; } });
}

function defaultRun(command, args, options) {
  const settings = { encoding: "utf8", maxBuffer: 512 * 1024 * 1024, timeout: STEP_TIMEOUT_MS, windowsHide: true, ...options };
  return command === "cargo" ? runCargoSync(args, settings) : spawnSync(command, args, settings);
}

function defaultRunAsync(command, args, options) {
  const settings = { encoding: "utf8", maxBuffer: 512 * 1024 * 1024, timeout: STEP_TIMEOUT_MS, windowsHide: true, ...options };
  return command === "cargo" ? runCargoAsync(args, settings) : spawnCollect(command, args, settings);
}

export function batchCargoExecute(label, { run = runCargoAsync, out = process.stdout, err = process.stderr } = {}) {
  return async (_command, args, settings) => {
    const { stdio, ...rest } = settings;
    const result = await run(args, { ...rest, timeout: STEP_TIMEOUT_MS, maxBuffer: 512 * 1024 * 1024 });
    if (stdio === "inherit") {
      for (const [stream, text] of [[out, result.stdout], [err, result.stderr]]) {
        for (const line of String(text ?? "").split(/\r?\n/)) if (line) stream.write(`[${label}] ${line}\n`);
      }
    }
    return result;
  };
}

let versionsTail = Promise.resolve();
const withVersionsLock = (task) => {
  const result = versionsTail.then(task);
  versionsTail = result.catch(() => {});
  return result;
};

async function defaultLoadWorkspaceModules(workspaceRoot) {
  const load = (file) => import(pathToFileURL(path.join(workspaceRoot, "scripts", "ci", file)).href);
  const [results, upload] = await Promise.all([load("test-results.mjs"), load("upload.mjs")]);
  return { results, checkNpmTarball: upload.checkNpmTarball };
}

export function allFeatureCheckSets(entry = {}, platform = undefined, crate = "<crate>") {
  const tested = hostFeatureSets(entry, platform, "featureSets", crate) ?? [[]];
  if (tested.some((features) => features.includes("--all-features"))) return [];
  return hostFeatureSets(entry, platform, "checkFeatureSets", crate) ?? defaultCheckFeatureSets(entry, crate);
}

const CONSUMER_ROW_KEYS = new Set(["manifestPath", "args", "kind", "targets", "locked"]);
const CONSUMER_KINDS = new Set(["check"]);
const CONSUMER_MANIFEST = /^ci\/consumers\/(?:[A-Za-z0-9._-]+\/)+Cargo\.toml$/;
const CONSUMER_TARGET = /^[A-Za-z0-9_]+(?:-[A-Za-z0-9_.]+){2,3}$/;
const CONSUMER_ARG_FLAGS = new Set(["--no-default-features", "--all-features", "--lib", "--bins", "--tests", "--examples", "--benches", "--all-targets"]);
const CONSUMER_FEATURE_FLAGS = new Set(["--features", "-F"]);
const CONSUMER_FEATURE_LIST = /^[A-Za-z0-9_][A-Za-z0-9_.+/?:,-]*$/;
const CONSUMER_ARGS_ALLOWED = `--features <list> (or --features=<list>, -F <list>), ${[...CONSUMER_ARG_FLAGS].join(", ")}`;

export function consumerRows(unit, entry = {}) {
  const rows = entry.consumerRows;
  if (rows === undefined) return [];
  const where = (index) => `${unit} consumerRows[${index}]`;
  if (!Array.isArray(rows)) refuse(`${unit}: consumerRows must be an array`);
  const seen = new Set();
  return rows.map((row, index) => {
    if (row === null || typeof row !== "object" || Array.isArray(row)) refuse(`${where(index)} must be an object`);
    for (const key of Object.keys(row)) if (!CONSUMER_ROW_KEYS.has(key)) refuse(`${where(index)}: unknown field ${JSON.stringify(key)} (allowed: ${[...CONSUMER_ROW_KEYS].join(", ")})`);
    const manifestPath = row.manifestPath;
    if (typeof manifestPath !== "string" || !CONSUMER_MANIFEST.test(manifestPath) || manifestPath.split("/").some((part) => part === "." || part === "..")) {
      refuse(`${where(index)}: manifestPath must be a relative ci/consumers/<name>/Cargo.toml path with forward slashes, got ${JSON.stringify(manifestPath)}`);
    }
    const kind = row.kind ?? "check";
    if (!CONSUMER_KINDS.has(kind)) refuse(`${where(index)}: kind must be one of ${[...CONSUMER_KINDS].join(", ")}, got ${JSON.stringify(kind)}`);
    if (row.locked !== undefined && row.locked !== true) refuse(`${where(index)}: locked must be true; a consumer row never runs without its lock file`);
    const args = row.args ?? [];
    if (!Array.isArray(args) || args.some((arg) => typeof arg !== "string" || arg === "")) refuse(`${where(index)}: args must be an array of non-empty strings`);
    for (let position = 0; position < args.length; position += 1) {
      const arg = args[position];
      if (CONSUMER_ARG_FLAGS.has(arg)) continue;
      if (CONSUMER_FEATURE_FLAGS.has(arg)) {
        const list = args[position + 1];
        if (typeof list !== "string" || !CONSUMER_FEATURE_LIST.test(list)) refuse(`${where(index)}: ${arg} needs a feature list (names separated by commas, not starting with "-"), got ${JSON.stringify(list)}`);
        position += 1;
        continue;
      }
      if (arg.startsWith("--features=") && CONSUMER_FEATURE_LIST.test(arg.slice("--features=".length))) continue;
      refuse(`${where(index)}: args may not contain ${JSON.stringify(arg)}; the row sets manifest path, lock, target and output itself, and allows only ${CONSUMER_ARGS_ALLOWED}`);
    }
    const targets = row.targets ?? [];
    if (!Array.isArray(targets) || targets.some((target) => typeof target !== "string" || !CONSUMER_TARGET.test(target))) refuse(`${where(index)}: targets must be an array of target triples`);
    if (new Set(targets).size !== targets.length) refuse(`${where(index)}: targets lists a triple twice`);
    const key = JSON.stringify([manifestPath, args, targets]);
    if (seen.has(key)) refuse(`${where(index)} repeats an earlier row`);
    seen.add(key);
    return { manifestPath, kind, args: [...args], targets: [...targets], locked: true };
  });
}

export function consumerRowInvocations(row) {
  const targets = row.targets.length ? row.targets : [null];
  return targets.map((target) => ({ command: "cargo", args: [row.kind, "--manifest-path", row.manifestPath, "--locked", ...(target ? ["--target", target] : []), ...row.args], test: false }));
}

function assertConsumerFiles(workspaceRoot, unit, rows, git = defaultGit) {
  let realRoot;
  try { realRoot = fs.realpathSync(workspaceRoot); } catch { refuse(`${unit}: cannot resolve the workspace ${workspaceRoot}`); }
  for (const row of rows) {
    for (const file of [row.manifestPath, row.manifestPath.replace(/Cargo\.toml$/, "Cargo.lock")]) {
      const absolute = path.join(workspaceRoot, file);
      if (!fs.existsSync(absolute)) refuse(`${unit}: consumer row needs ${file}, which is not in the workspace`);
      let real;
      try { real = fs.realpathSync(absolute); } catch { refuse(`${unit}: consumer row file ${file} cannot be resolved`); }
      if (path.relative(realRoot, real) !== path.normalize(file)) refuse(`${unit}: consumer row file ${file} resolves outside its own path in the workspace (${real}); a symlink is not allowed`);
      if (git(["ls-files", "--error-unmatch", "--", file], workspaceRoot) === null) refuse(`${unit}: consumer row file ${file} is not tracked by git; commit it first`);
    }
  }
}

const consumerDirs = (rows) => [...new Set(rows.map((row) => path.posix.dirname(row.manifestPath)))];

export const GATE_CONFIG_FILES = Object.freeze(["ci/gate.config.json", "ci/asset-gated.json"]);

export { CROSS_TARGETS, ZIG_TARGETS, CROSS_CC_ENV, crossTargetsFor, crossCompileEnv } from "./cross-targets.mjs";

export function npmBuildClosureArgs(unit) {
  if (typeof unit !== "string" || unit.length > 214 || !/^(?:@[a-z0-9][a-z0-9._-]*\/)?[a-z0-9][a-z0-9._-]*$/.test(unit) || unit.includes("...")) throw new Error("invalid npm package name for workspace build");
  return ["-r", "--workspace-concurrency=1", "--filter", `${unit}...`, "run", "--if-present", "build"];
}

export function localTestPlan({ kind, unit, dir, config, manifest, batch = false, platform = "darwin" }) {
  if (kind === "npm") {
    return {
      id: `npm:${dir}`, featureLabels: ["default"],
      steps: [
        { command: "pnpm", args: npmBuildClosureArgs(unit), test: false },
        ...(manifest?.scripts?.test ? [{ command: "pnpm", args: ["--dir", dir, "run", "test"], test: true }] : []),
      ],
    };
  }
  const entry = config?.rust?.[unit] ?? {};
  const gateHost = platform === "win32" ? "windows" : "macos";
  if (entry.os && !entry.os.includes(gateHost)) refuse(`${unit} is restricted to ${entry.os.join(", ")} by ci/gate.config.json; it cannot be qualified on this ${platform === "win32" ? "Windows host" : "Mac"}`);
  const featureSets = hostFeatureSets(entry, platform, "featureSets", unit) ?? [[]];
  const crossSets = crossFeatureSets(entry, platform, "featureSets", unit) ?? [[]];
  const steps = [];
  for (const features of featureSets) {
    steps.push({ command: "cargo", args: ["test", "-p", unit, "--message-format=json-render-diagnostics", ...features, "--no-fail-fast", "--", "--show-output"], test: true });
    if (entry.alsoSerial) steps.push({ command: "cargo", args: ["test", "-p", unit, "--message-format=json-render-diagnostics", ...features, "--no-fail-fast", "--", "--test-threads=1", "--show-output"], test: true });
  }
  if (!batch) for (const features of featureSets) steps.push({ command: "cargo", args: ["clippy", "-p", unit, "--message-format=json-render-diagnostics", "--no-deps", "--all-targets", ...features, "--", "-D", "warnings"], test: false });
  if (!batch) for (const target of scopedCrossTargets(entry, platform)) {
    for (const features of crossSets) {
      const env = crossCompileEnv(target);
      if (!env) refuse(`RK_CROSS_CC_UNPROVISIONED: the zig C toolchain for ${target} is not provisioned; run node scripts/ci/provision-zig.mjs <managed data root>/zig (or set RIGHTKIT_CROSS_CC_DIR)`);
      steps.push({ command: "cargo", args: ["clippy", "-p", unit, "--message-format=json-render-diagnostics", "--no-deps", "--all-targets", "--target", target, ...features, "--", "-D", "warnings"], test: false, ...(env ? { env } : {}) });
    }
  }
  const checkSets = allFeatureCheckSets(entry, platform, unit);
  for (const features of checkSets) steps.push({ command: "cargo", args: ["check", "-p", unit, "--message-format=json-render-diagnostics", "--all-targets", ...features], test: false });
  const docSets = [...new Map([...featureSets, ...checkSets].map((features) => [JSON.stringify(features), features])).values()];
  for (const features of docSets) steps.push({ command: "cargo", args: ["doc", "-p", unit, "--message-format=json-render-diagnostics", "--no-deps", ...features], test: false, env: { RUSTDOCFLAGS: "-D warnings" } });
  const consumers = consumerRows(unit, entry);
  for (const row of consumers) steps.push(...consumerRowInvocations(row));
  const featureLabels = featureSets.map((features) => features.join(" ") || "default");
  if (featureLabels.length === 0 && !crateRunsOn(entry, platform)) featureLabels.push(`not built on ${platform} (ci/gate.config.json platforms)`);
  return { id: `rust:${unit}`, featureLabels, consumerRows: consumers, steps };
}

export function compileRequirements({ kind, unit, dir, config, manifest, platform = "darwin", workspace, env, assetGated = {}, allowIgnored = false, allowIgnoredUnits = [], jobs, formatProven = false }) {
  if (kind !== "cargo" && kind !== "npm") throw new Error(`unsupported compile requirement kind ${kind}`);
  if (kind === "cargo" && (typeof workspace !== "string" || !workspace)) throw new Error("authenticated Cargo workspace is required");
  if (!env || typeof env !== "object" || Array.isArray(env)) throw new Error("publisher execution environment is required");
  if (!Array.isArray(allowIgnoredUnits)) throw new Error("allowIgnoredUnits must be an array");
  const plan = localTestPlan({ kind, unit, dir, config, manifest, batch: false, platform });
  const gated = Object.hasOwn(assetGated[kind === "npm" ? "npm" : "crates"] ?? {}, unit);
  const executionEnv = testEnv({ env }, gated);
  const configReason = kind === "cargo" && typeof config?.rust?.[unit]?.allowIgnored === "string" ? config.rust[unit].allowIgnored.trim() : "";
  const ignoredAllowed = Boolean(allowIgnored || allowIgnoredUnits.includes(unit) || configReason);
  const steps = [...plan.steps];
  if (kind === "cargo" && !formatProven) steps.unshift({ command: "cargo", args: qualifyFmtArgs(unit), test: false });
  const requirements = [];
  const add = (requirement) => requirements.push({ id: `publisher:${kind}:${unit}:${requirements.length}`, ...requirement, coverageKey: sha256(JSON.stringify(requirement)) });
  if (kind === "cargo") add({ workspace, cwd: dir, executable: null, internal: "scanCrateForSecrets", argv: [dir], env: {}, phase: "check" });
  for (const step of steps) {
    const consumer = step.command === "cargo" && step.args.includes("--manifest-path");
    const manifestIndex = step.args.indexOf("--manifest-path");
    const requirementWorkspace = consumer ? path.posix.dirname(step.args[manifestIndex + 1]) : kind === "cargo" ? workspace : ".";
    const cwd = consumer ? requirementWorkspace : kind === "npm" ? "." : dir;
    const stepArgs = consumer ? step.args.filter((_, i) => i !== manifestIndex && i !== manifestIndex + 1) : step.args;
    const argv = step.command === "cargo" ? oneOutput(withCargoJobs(stepArgs, jobs), { platform }) : [...stepArgs];
    add({ workspace: requirementWorkspace, cwd, executable: step.command, argv, env: { ...executionEnv, ...(step.env ?? {}) }, phase: step.test ? "test" : "compile" });
  }
  return {
    unit, requirements, consumerWorkspaces: [...new Set((plan.consumerRows ?? []).map((row) => path.posix.dirname(row.manifestPath)))],
    verdict: { source: "judgeUnit", allowNoTests: true, allowIgnored: ignoredAllowed, allowIgnoredReason: configReason || null, allowMissingAssets: gated, requireZeroFailed: true, rejectTruncatedTestOutput: true, brokerCompiledTestsRunOutsideBroker: true },
    sourceObligations: { cleanUnitAndGateConfig: true, cleanTrackedConsumerManifestsAndLocks: true },
  };
}

const bodyOf = ({ workspace, cwd, executable, internal, argv, env, phase }) => ({ workspace, cwd, executable, ...(internal === undefined ? {} : { internal }), argv, env, phase });


export function proveWorkspaceCwd({ requirement: r, snapshot, checkout, toolchainOf, exists = fs.existsSync }) {
  const no = (reason) => ({ cwd: r.cwd, normalized: false, reason });
  const testRow = r.phase === "test" && r.argv[0] === "test";
  if (r.executable !== "cargo" || !(r.phase === "compile" ? ["check", "clippy", "doc"].includes(r.argv[0]) : testRow) || r.workspace === r.cwd) return no("not a movable Cargo check, clippy, doc or test");
  const workspace = path.resolve(snapshot, r.workspace); const cwd = path.resolve(snapshot, r.cwd);
  const relative = path.relative(workspace, cwd);
  if (!relative || relative.startsWith("..") || path.isAbsolute(relative)) return no("working directory is outside workspace");
  const cut = testRow ? r.argv.indexOf("--") : -1;
  if (cut >= 0 && !r.argv.slice(cut + 1).every((a) => /^--[a-z][a-z0-9-]*(?:=[0-9]+)?$/.test(a))) return no("unproven test executable argument");
  const args = cut >= 0 ? r.argv.slice(0, cut) : r.argv; let packages = 0;
  for (let i = 1; i < args.length; i += 1) {
    const a = args[i];
    if (a === "-p") { if (!/^[a-zA-Z0-9_-]+$/.test(args[++i] ?? "")) return no("invalid package selector"); packages += 1; }
    else if (["--target", "--jobs", "--profile", "-D"].includes(a)) { if (!/^[a-zA-Z0-9_.-]+$/.test(args[++i] ?? "")) return no("cwd-sensitive argument"); }
    else if (!["--", "--no-deps", "--no-fail-fast", "--all-targets", "--all-features", "--no-default-features", "--locked", "--frozen", "--offline", "--message-format=json-render-diagnostics"].includes(a)) return no(`unproven argument ${a}`);
  }
  if (packages !== 1) return no("requires exactly one package selector");
  for (const [key, value] of Object.entries(r.env)) {
    if (typeof value !== "string") return no(`non-string environment ${key}`);
    if (/^(?:PATH|Path)$/.test(key) && value.split(path.delimiter).some((part) => !path.isAbsolute(part))) return no(`cwd-sensitive environment ${key}`);
    if (/^(?:RUSTFLAGS|RUSTDOCFLAGS|CARGO_ENCODED_RUSTFLAGS|CARGO_TARGET_.*_RUSTFLAGS)$/.test(key) && value && !/^(?:-D\s*warnings|-A\s*warnings)$/.test(value.trim())) return no(`unproven compiler flags in ${key}`);
    if (/^(?:CARGO_|RUST|CC(?:_|$)|CXX(?:_|$)|AR(?:_|$)|PKG_CONFIG)/.test(key) && (/[\\/]/.test(value) && !path.isAbsolute(value) || /(?:^|\s)\.{1,2}[\\/]/.test(value))) return no(`cwd-sensitive environment ${key}`);
  }
  for (const root of [snapshot, checkout]) {
    let at = path.resolve(root, r.workspace);
    for (const part of relative.split(path.sep)) {
      at = path.join(at, part);
      for (const file of [".cargo/config", ".cargo/config.toml", "rust-toolchain", "rust-toolchain.toml"]) if (exists(path.join(at, file))) return no(`cwd override ${path.relative(root, path.join(at, file))}`);
    }
  }
  if (typeof toolchainOf !== "function") return no("effective toolchain is unverified");
  let toolchains;
  try { toolchains = [snapshot, checkout].flatMap((root) => [r.workspace, r.cwd].map((dir) => toolchainOf(path.resolve(root, dir)))); } catch { return no("effective toolchain probe failed"); }
  const locations = ["snapshot workspace", "snapshot unit", "checkout workspace", "checkout unit"];
  for (const [i, probe] of toolchains.entries()) if (!(typeof probe === "string" ? probe : probe?.toolchain)) return no(`effective toolchain unavailable at ${locations[i]} (${typeof probe?.error === "string" && /^(?:spawn-error|exit-(?:\d+|unknown))$/.test(probe.error) ? probe.error : "empty-result"})`);
  if (new Set(toolchains.map((probe) => typeof probe === "string" ? probe : probe.toolchain)).size !== 1) return no("effective toolchain differs across workspace and unit");
  return { cwd: r.workspace, normalized: true, reason: "matching Cargo config and effective toolchain" };
}

export async function runPublisherSecretRequirement({ requirement, snapshot, commit, tree, verifySnapshot }) {
  if (requirement?.internal !== "scanCrateForSecrets" || requirement.phase !== "check" || requirement.executable !== null || requirement.argv?.length !== 1 || requirement.argv[0] !== requirement.cwd || sha256(JSON.stringify(bodyOf(requirement))) !== requirement.coverageKey || !/^crates\/rightkit-[a-z0-9-]+$/.test(requirement.cwd) || typeof verifySnapshot !== "function" || !/^[0-9a-f]{40,64}$/.test(commit ?? "") || !/^[0-9a-f]{40,64}$/.test(tree ?? "")) throw new Error("invalid publisher secret scan or snapshot binding");
  const root = fs.realpathSync(snapshot); const directory = fs.realpathSync(path.join(root, requirement.cwd));
  if (!directory.startsWith(`${root}${path.sep}`)) throw new Error("crate secret scan escapes the snapshot");
  if (await verifySnapshot() !== true) throw new Error("snapshot verification failed before secret scan");
  const findings = scanCrateForSecrets(directory);
  if (await verifySnapshot() !== true) throw new Error("snapshot verification failed after secret scan");
  const evidence = { id: requirement.id, coverageKey: requirement.coverageKey, commit, tree, status: findings.length ? "fail" : "pass", findings };
  return { ...evidence, evidenceHash: sha256(JSON.stringify(evidence)) };
}

export function publisherRequirementsForUnits({ selected, snapshot, rustUnits, npmUnits, platform, env }) {
  if (!Array.isArray(selected) || !Array.isArray(rustUnits) || !Array.isArray(npmUnits)) throw new Error("verified unit discovery is required");
  const readJson = (file) => JSON.parse(fs.readFileSync(path.join(snapshot, file), "utf8"));
  const config = readJson("ci/gate.config.json");
  const assetGated = readJson("ci/asset-gated.json");
  const out = [];
  for (const row of selected) {
    const cargo = /^cargo:(rightkit-[a-z0-9-]+)$/.exec(row.selector);
    const npm = /^npm:(@rightkit\/[a-z0-9-]+)$/.exec(row.selector);
    if (!cargo && !npm) throw new Error(`unsupported selector ${row.selector}`);
    const kind = cargo ? "cargo" : "npm"; const unit = (cargo ?? npm)[1];
    const dir = cargo ? `crates/${unit}` : `packages/${unit.slice("@rightkit/".length)}`;
    if (row.dir !== dir) throw new Error(`${row.selector}: selected directory differs from canonical directory`);
    const discovered = (cargo ? rustUnits : npmUnits).find((u) => u.dir === dir);
    if (!discovered) throw new Error(`${row.selector}: selected unit is absent from authenticated workspace discovery`);
    if (cargo && (discovered.crate ?? discovered.name) !== unit) throw new Error(`${row.selector}: discovered Cargo identity differs`);
    const manifest = npm ? readJson(`${dir}/package.json`) : null;
    if (npm && manifest?.name !== unit) throw new Error(`${row.selector}: npm manifest identity differs`);
    if (npm && manifest.private === true && !manifest.scripts?.build && !manifest.scripts?.test) throw new Error(`${row.selector}: private unit has no own build or test script; recursive workspace build cannot prove its coverage`);
    const planned = compileRequirements({ kind, unit, dir, config, manifest, platform, workspace: cargo ? discovered.cargoDir : ".", env, assetGated, formatProven: true });
    out.push({ selector: row.selector, dir, ...planned });
  }
  return out;
}

export function batchClippyInvocations(layer, { featuresOf = () => [], featureSetsOf = (unit) => [featuresOf(unit)], crossSetsOf = featureSetsOf, assetGatedOf = () => false, crossTargetsOf = () => [], workspaceOf = () => "." } = {}) {
  const invocations = [];
  const groups = new Map();
  const namesFeatures = (features) => features.some((f) => f === "--features" || f === "-F" || f.startsWith("--features=") || /^-F.+/.test(f));
  const add = (unit, features, target) => {
    const env = target ? crossCompileEnv(target) : null;
    if (target && !env) throw new Error(`RK_CROSS_CC_UNPROVISIONED: the zig C toolchain for ${target} is not provisioned; run node scripts/ci/provision-zig.mjs <managed data root>/zig (or set RIGHTKIT_CROSS_CC_DIR)`);
    const assetGated = assetGatedOf(unit);
    const workspace = workspaceOf(unit);
    const tail = ["--message-format=json-render-diagnostics", "--no-deps", "--all-targets", ...(target ? ["--target", target] : []), ...features, "--", "-D", "warnings"];
    if (namesFeatures(features)) { invocations.push({ crates: [unit], workspace, assetGated, ...(env ? { env } : {}), args: ["clippy", "-p", unit, ...tail] }); return; }
    const key = JSON.stringify([workspace, features, target, assetGated, env]);
    const existing = groups.get(key);
    if (existing) { existing.crates.push(unit); existing.args.splice(1 + 2 * (existing.crates.length - 1), 0, "-p", unit); return; }
    const invocation = { crates: [unit], workspace, assetGated, ...(env ? { env } : {}), args: ["clippy", "-p", unit, ...tail] };
    groups.set(key, invocation);
    invocations.push(invocation);
  };
  for (const unit of layer) {
    const sets = featureSetsOf(unit) ?? [[]];
    const unique = sets.filter((set, index) => sets.findIndex((other) => JSON.stringify(other ?? []) === JSON.stringify(set ?? [])) === index);
    const crossKeys = new Set((crossSetsOf(unit) ?? sets).map((set) => JSON.stringify(set ?? [])));
    for (const set of unique) {
      const features = set ?? [];
      add(unit, features, null);
      if (crossKeys.has(JSON.stringify(features))) for (const target of crossTargetsOf(unit)) add(unit, features, target);
    }
  }
  return invocations;
}

const sha256 = (bytes) => crypto.createHash("sha256").update(bytes).digest("hex");
const tarballName = (name, version) => `${name.replace(/^@/, "").replace("/", "-")}-${version}.tgz`;
const tail = (text, lines = 40) => String(text ?? "").split(/\r?\n/).slice(-lines).join("\n");

const testEnv = (deps, isAssetGated) => testProgramEnv(deps.env ?? process.env, isAssetGated);

function assertLocalHost(deps, workspaceRoot, kind, { qualifyOnly = false, unit = null } = {}) {
  const platform = deps.platform ?? process.platform;
  if (!(deps.localBuildGranted ?? localBuildGranted)(workspaceRoot)) refuse(`--local needs the local-build grant: a committed ${LOCAL_BUILD_FILE} (allow "build-test-publish") naming this repository at ${workspaceRoot}`);
  if (!Object.hasOwn(LOCAL_HOST_POLICIES, platform)) refuse(`--local runs on the Mac (host policy: darwin-only), Windows (host policy: win32-only) or a Linux direct origin (linux-direct); this host is ${platform}`);
  if (kind === "npm" && platform !== "darwin" && !qualifyOnly) refuse(`publish npm --local uploads only through publish-local npm; on ${platform} it qualifies (--qualify-only, the gate's unit stages)`);
  return platform;
}

export function requireEngineDoor(parsed, { env = process.env, git = defaultGit, command = "right-release publish --local", doorRefusal: refusalOf = doorRefusal, ...gate } = {}) {
  const root = parsed.workspaceRoot;
  const common = git(["rev-parse", "--git-common-dir"], root);
  const commit = git(["rev-parse", "HEAD"], root);
  if (!common || !/^[0-9a-f]{40}$/.test(commit ?? "")) refuse(`${command} runs only in a git checkout with a commit the gate has stored (no HEAD or common dir in ${root}): have right-release run the gate's package stage for this commit first (the door has no --to package)`);
  const denial = refusalOf({ cwd: root, env, command, stage: "package", ...gate });
  if (denial) refuse(denial);
  return { commit, commonDir: path.resolve(root, common) };
}

export async function runLocalPublish(kind, argv, deps = {}) {
  const parsed = parseLocalPublishArgs(kind, argv, deps.cwd);
  if (!parsed.qualifyOnly) refuseHostUpload(`right-release publish ${kind} --local`);
  return runLocalPublishUploadEngine(kind, argv, deps);
}

export async function runLocalPublishUploadEngine(kind, argv, deps = {}) {
  const parsed = parseLocalPublishArgs(kind, argv, deps.cwd);
  (deps.requireDoor ?? requireEngineDoor)(parsed, { env: deps.env ?? process.env, ...(deps.doorRefusal ? { doorRefusal: deps.doorRefusal } : {}), ...(deps.gateDoor ?? {}), command: `right-release publish ${kind} --local` });
  if (parsed.batch) return runLocalPublishBatch(parsed, deps);
  return publishUnit(parsed, deps, null);
}

const unitStages = new WeakMap();

export function sourceGit(source, git = defaultGit) {
  return (args, cwd) => {
    const [a, b] = args;
    if (a === "rev-parse" && b === "HEAD") return source.commit;
    if (a === "rev-parse" && b === "HEAD^{tree}") return source.tree;
    if (a === "status") return "";
    if (a === "show" && /^HEAD:/.test(b ?? "")) return git(["show", `${source.commit}:${b.slice(5)}`], source.checkout);
    if (a === "ls-files" && b === "--error-unmatch") { const files = args.slice(args.indexOf("--") + 1); for (const f of files) if (git(["cat-file", "-e", `${source.commit}:${f}`], source.checkout) === null) return null; return files.join("\n"); }
    return git(args, source.checkout);
  };
}

export function localBuildGrantedAt(source, git = defaultGit) {
  try {
    const grant = JSON.parse(git(["show", `${source.commit}:${LOCAL_BUILD_FILE}`], source.checkout) ?? "null");
    if (grant?.allow !== "build-test-publish" || typeof grant.repository !== "string") return false;
    const origin = git(["config", "--get", "remote.origin.url"], source.checkout) ?? "";
    const repo = /github\.com[:/]([^/]+\/[^/.\s]+?)(?:\.git)?\/?$/i.exec(origin)?.[1];
    return !!repo && repo.toLowerCase() === grant.repository.toLowerCase();
  } catch { return false; }
}

function assertUnitDoor(root, stage, env, identity, source = null) {
  const commit = source ? source.commit : defaultGit(["rev-parse", "HEAD"], root);
  const tree = source ? source.tree : defaultGit(["rev-parse", "HEAD^{tree}"], root);
  const common = defaultGit(["rev-parse", "--git-common-dir"], source ? source.checkout : root);
  if (!/^[0-9a-f]{40}$/.test(commit ?? "") || !/^[0-9a-f]{40}$/.test(tree ?? "") || !common) refuse("cannot bind unit stage to HEAD and tree");
  if (identity && (identity.commit !== commit || identity.tree !== tree)) refuse("unit stage HEAD or tree changed");
  const dirty = source ? "" : defaultGit(["status", "--porcelain", "--untracked-files=no"], root);
  if (dirty === null || dirty !== "") refuse("unit stage requires a clean tracked checkout");
  const commonDir = path.resolve(source ? source.checkout : root, common);
  const denial = requireDoorRun({ env, commonDir, commit, command: `unit ${stage}` });
  if (denial) refuse(denial);
  let run;
  try { run = JSON.parse(fs.readFileSync(path.join(gateStateDir(commonDir), "runs", `${env.RK_GATE_RUN}.json`), "utf8")); } catch { refuse("cannot read the unit door run"); }
  if (run.stage !== stage || run.tree !== tree) refuse(`unit ${stage} needs its own live door run for this tree`);
  return { commit, tree };
}

export async function compileLocalUnit(kind, argv, { env = process.env, source = null } = {}) {
  const parsed = parseLocalPublishArgs(kind, argv);
  if (!parsed.qualifyOnly || parsed.batch) refuse("unit stages require one --qualify-only unit and a new bundle");
  const identity = assertUnitDoor(parsed.workspaceRoot, "compile", env, undefined, source);
  const runner = publishUnitStages(parsed, source ? { env, git: sourceGit(source), localBuildGranted: () => localBuildGrantedAt(source) } : { env }, null);
  try {
    const step = await runner.next();
    if (step.done || step.value?.stage !== "compile") refuse("unit compile did not complete");
    assertUnitDoor(parsed.workspaceRoot, "compile", env, identity, source);
    const state = Object.freeze({});
    unitStages.set(state, { runner, parsed, identity, source, stage: "compile", compileRequests: [...(step.value.brokerRequests ?? [])], tests: step.value.tests ?? null });
    return state;
  } catch (error) { await runner.return(); throw error; }
}

async function advanceLocalUnit(state, expected, stage, env) {
  const entry = unitStages.get(state);
  if (!entry || entry.stage !== expected) refuse(`unit ${stage} requires this process's completed ${expected} stage`);
  entry.stage = "running";
  try {
    assertUnitDoor(entry.parsed.workspaceRoot, stage, env, entry.identity, entry.source);
    const step = await entry.runner.next(env);
    if (stage === "package" ? step.done || step.value?.stage !== "package" : !step.done || !step.value?.qualifiedOnly) refuse(`unit ${stage} did not complete`);
    assertUnitDoor(entry.parsed.workspaceRoot, stage, env, entry.identity, entry.source);
    entry.stage = stage;
    if (stage === "qualify") unitStages.delete(state);
    return step.value;
  } catch (error) { unitStages.delete(state); await entry.runner.return(); throw error; }
}

export const packageLocalUnit = (state, { env = process.env } = {}) => advanceLocalUnit(state, "compile", "package", env);
export const qualifyLocalUnit = (state, { env = process.env } = {}) => advanceLocalUnit(state, "package", "qualify", env);
export const localUnitCompileRequests = (state) => [...(unitStages.get(state)?.compileRequests ?? [])];
export const localUnitCompileTests = (state) => unitStages.get(state)?.tests ?? null;
export async function closeLocalUnit(state) {
  const entry = unitStages.get(state);
  if (entry) { unitStages.delete(state); await entry.runner.return(); }
}

async function publishUnit(parsed, deps, batch) {
  const runner = publishUnitStages(parsed, deps, batch);
  let result;
  do { result = await runner.next(); } while (!result.done);
  return result.value;
}


export function hostScratchRoot(platform, exists = fs.existsSync) {
  const root = platform === "win32" ? "D:\\scratch" : "/Volumes/D/scratch";
  return exists(root) ? root : os.tmpdir();
}

async function* publishUnitStages(parsed, deps, batch) {
  const log = deps.log ?? ((line) => process.stdout.write(`${line}\n`));
  const { kind, unit, allowIgnored, workspaceRoot } = parsed;
  const git = deps.git ?? defaultGit;
  const readJson = deps.readJson ?? defaultReadJson;
  const brokerRequests = [];
  const noteBrokerRequests = (result) => { for (const [, id] of `${result?.stdout ?? ""}\n${result?.stderr ?? ""}`.matchAll(/^rustright: request ([0-9a-f-]{36})/gm)) if (!brokerRequests.includes(id)) brokerRequests.push(id); return result; };
  const runWith = (launch) => (command, args, options) => {
    const target = command === "pnpm" ? buildLaunch(command, args, { env: options?.env ?? process.env, platform: deps.platform ?? process.platform, exists: fs.existsSync }) : { command, args };
    const result = launch(target.command, target.args, options);
    return typeof result?.then === "function" ? result.then(noteBrokerRequests) : noteBrokerRequests(result);
  };
  const run = runWith(deps.run ?? (batch ? defaultRunAsync : defaultRun));
  const runAhead = runWith(deps.run ?? defaultRunAsync);


  const platform = assertLocalHost(deps, workspaceRoot, kind, { qualifyOnly: parsed.qualifyOnly, unit: parsed.unit });
  if (platform === "linux" && !parsed.qualifyOnly) refuse("a Linux direct origin qualifies only (--qualify-only); the upload is publish.yml with admission=direct (GB-29, rightkit#1341)");
  if (parsed.qualifyOnly && fs.existsSync(parsed.bundleDir)) refuse(`qualification bundle already exists: ${parsed.bundleDir}`);
  const dir = kind === "npm" ? `packages/${unit.slice("@rightkit/".length)}` : `crates/${unit}`;
  const unitPath = path.join(workspaceRoot, dir);
  if (!fs.existsSync(unitPath)) refuse(`unit directory not found: ${unitPath}`);
  let manifest = null; let version;
  if (kind === "npm") {
    manifest = readJson(path.join(unitPath, "package.json")) ?? refuse(`cannot read ${dir}/package.json`);
    if (manifest.name !== unit) refuse(`${dir}/package.json is ${manifest.name}, not ${unit}`);
    if (manifest.private === true) refuse(`${unit} is private and is never published`);
    version = manifest.version;
  } else {
    const pkg = (deps.readCargoPackage ?? readCargoPackage)(unitPath);
    if (pkg.name !== unit) refuse(`Cargo.toml [package].name ${JSON.stringify(pkg.name)} differs from --crate ${unit}`);
    version = pkg.version;
  }
  if (typeof version !== "string" || !version.trim()) refuse(`${unit} has no literal version`);
  const head = git(["rev-parse", "HEAD"], workspaceRoot);
  if (!head || !/^[0-9a-f]{40}$/.test(head)) refuse("cannot resolve HEAD");
  if (batch) {
    if (head !== batch.head) refuse(`${unit}: HEAD moved to ${head} during the batch (batch commit ${batch.head})`);
    const tree = git(["rev-parse", "HEAD^{tree}"], workspaceRoot);
    if (tree !== batch.tree) refuse(`${unit}: HEAD tree ${tree} differs from the batch tree ${batch.tree}`);
  }
  const feedPath = "packages/release/rightkit-versions.json";
  const siblingDirs = kind === "cargo" ? pathDependencyDirs(unitPath).map((sibling) => path.relative(workspaceRoot, sibling).split(path.sep).join("/")).filter((sibling) => sibling && !sibling.startsWith("..")) : [];
  const guardedPaths = [dir, ...siblingDirs, ...GATE_CONFIG_FILES, ...(parsed.qualifyOnly && kind === "npm" ? [feedPath] : [])];
  const dirty = git(["status", "--porcelain", "--", ...guardedPaths], workspaceRoot);
  if (dirty === null) refuse(`cannot read git status for ${dir}`);
  if (dirty !== "") refuse(`tree is not clean for ${dir} or the gate config (${GATE_CONFIG_FILES.join(", ")}); commit first:\n${dirty}`);
  if (parsed.qualifyOnly && kind === "npm") {
    const feedFile = path.join(workspaceRoot, feedPath);
    if (unit === "@rightkit/release" && !fs.existsSync(feedFile)) refuse(`${unit}: committed ${feedPath} is required before packing`);
    if (fs.existsSync(feedFile)) {
      const committedFeed = git(["show", `HEAD:${feedPath}`], workspaceRoot);
      if (committedFeed === null || committedFeed !== fs.readFileSync(feedFile, "utf8").trim()) refuse(`${feedPath} must match the committed HEAD before qualification`);
      const feed = readJson(feedFile) ?? refuse(`cannot read ${feedPath}`);
      if (feed.stagedNpm?.[unit] !== version && feed.registry?.npm?.[unit] !== version) refuse(`${unit}@${version}: stage the version in ${feedPath} and commit it before qualification`);
    }
  }
  log(`[right-release] local publish ${kind}:${unit}@${version} at ${head.slice(0, 12)} (local-build grant, ${LOCAL_HOST_POLICIES[platform]} policy)`);

  const gateConfig = readJson(path.join(workspaceRoot, "ci", "gate.config.json")) ?? {};
  const assetGated = readJson(path.join(workspaceRoot, "ci", "asset-gated.json")) ?? {};
  const gatedSection = assetGated[kind === "npm" ? "npm" : "crates"] ?? {};
  const isAssetGated = Object.hasOwn(gatedSection, unit);
  const plan = localTestPlan({ kind, unit, dir, config: gateConfig, manifest, batch: Boolean(batch), platform });
  if (plan.consumerRows?.length) {
    assertConsumerFiles(workspaceRoot, unit, plan.consumerRows, git);
    const consumerDirty = git(["status", "--porcelain", "--", ...consumerDirs(plan.consumerRows)], workspaceRoot);
    if (consumerDirty === null) refuse(`cannot read git status for the consumer rows of ${unit}`);
    if (consumerDirty !== "") refuse(`tree is not clean for the consumer rows of ${unit}; commit first:\n${consumerDirty}`);
  }
  if (parsed.qualifyOnly && kind === "cargo") {
    const violations = (deps.scanSecrets ?? scanCrateForSecrets)(unitPath);
    if (violations.length) refuse(`qualification secret scan rejected: ${violations.join(", ")}`);
    plan.steps.unshift({ command: "cargo", args: qualifyFmtArgs(unit), test: false });
  }
  const modules = await (deps.loadWorkspaceModules ?? defaultLoadWorkspaceModules)(workspaceRoot);
  const { ResultScanner, TEST_COMMAND, judgeUnit } = modules.results;
  const env = testEnv(deps, isAssetGated);
  const configReason = kind === "cargo" && typeof gateConfig?.rust?.[unit]?.allowIgnored === "string" ? gateConfig.rust[unit].allowIgnored.trim() : "";
  const ignoredAllowed = Boolean(allowIgnored || parsed.allowIgnoredUnits?.includes(unit) || configReason);
  const steps = parsed.qualifyOnly && kind === "cargo" ? [{ command: `scanCrateForSecrets ${dir}`, ok: true }] : [];
  const stepCwdOf = (step) => (kind === "cargo" && step.command === "cargo" && !step.args.includes("--manifest-path") ? unitPath : workspaceRoot);
  const launchStep = (launch, step) => launch(step.command, step.command === "cargo" ? oneOutput(withCargoJobs(step.args, parsed.jobs), { platform }) : step.args, { cwd: stepCwdOf(step), env: step.env ? { ...env, ...step.env } : env });
  // GC-A35: in a snapshot stage on a broker host, every cargo step goes to the broker up front, so the broker always holds the
  // unit's next job while the gate reads one's output or runs its compiled tests. Results are still read and judged in plan
  // order; local steps still run one at a time in their place. Nothing is left running: a failing step waits for the rest.
  const ahead = !batch && (deps.submitAhead ?? ((stepEnv) => cargoSeamCarried(stepEnv, platform)))(env);
  const submitted = ahead ? submitCargoStepsAhead(plan.steps, (step) => launchStep(runAhead, step)) : new Map();
  if (submitted.size > 1) log(`[right-release] ${plan.id}: ${submitted.size} cargo steps submitted to the broker together; results are read in plan order (GC-A35)`);
  try {
    for (const [index, step] of plan.steps.entries()) {
      const commandText = `${step.command} ${step.args.join(" ")}`;
      log(`[right-release] ${plan.id}: ${commandText}`);
      const stepCwd = stepCwdOf(step);
      const result = await (submitted.get(index) ?? launchStep(run, step));
      const row = { command: commandText, ok: false, isTest: step.test && TEST_COMMAND.test(commandText) };
      if (result.error || result.status !== 0) {
        steps.push(row);
        refuse(`${plan.id} step failed (${result.error?.message ?? `exit ${result.status}`}): ${commandText}\nstdout:\n${stepFailureOutput(result.stdout)}\nstderr:\n${stepFailureOutput(result.stderr)}`);
      }
      row.ok = true;
      if (row.isTest && step.command === "cargo" && BROKER_COMPILED_ONLY.test(`${result.stderr ?? ""}\n${result.stdout ?? ""}`)) {
        const ran = await (deps.runCompiledTests ?? runCompiledTests)({ unit, step, result, cwd: stepCwd, env: step.env ? { ...env, ...step.env } : env });
        if (ran.status !== "pass") { steps.push(row); refuse(`${plan.id} tests not run or failed (${ran.code}): ${ran.detail}`); }
        if ((ran.outputs ?? []).some((o) => o?.truncated === true)) { steps.push(row); refuse(`${plan.id}: a test executable's output exceeded the kept tail, so its SKIP markers cannot be counted`); }
        const marks = new ResultScanner(); for (const o of ran.outputs ?? []) { marks.push(`${o?.stdout ?? ""}\n`); marks.push(`${o?.stderr ?? ""}\n`); }
        const scanned = marks.finish();
        Object.assign(row, { executed: ran.results.pass, failed: ran.results.fail, ignored: ran.results.skipped, skipped: scanned.skipped, binaries: ran.results.binaries });
        steps.push(row);
        continue;
      }
      if (row.isTest) {
        const out = new ResultScanner(); const err = new ResultScanner();
        out.push(result.stdout ?? ""); err.push(result.stderr ?? "");
        const a = out.finish(); const b = err.finish();
        Object.assign(row, { executed: a.executed + b.executed, failed: a.failed + b.failed, ignored: a.ignored + b.ignored, skipped: a.skipped + b.skipped, binaries: a.binaries + b.binaries });
      }
      steps.push(row);
    }
  } finally {
    if (submitted.size) await Promise.allSettled(submitted.values());
  }
  const verdict = judgeUnit({ name: unit, steps: steps.map((s) => ({ ...s, unit: plan.id })), allowNoTests: true, allowIgnored: ignoredAllowed ? [unit] : [], allowMissingAssets: isAssetGated ? [unit] : [] });
  if (verdict.status === "fail" || steps.some((s) => s.failed > 0)) refuse(`${plan.id} not qualified: ${verdict.problems.join("; ") || "failed tests reported"}`);
  log(`[right-release] ${plan.id}: ${verdict.executed} passed, 0 failed, ${verdict.skipped} skipped, ${verdict.ignored} ignored${isAssetGated ? " (asset-gated: RIGHTKIT_REQUIRE_ASSETS=0, skips recorded)" : ""}`);
  const packageEnv = yield { stage: "compile", kind, name: unit, version, commit: head, brokerRequests: brokerRequests.splice(0), tests: { executed: verdict.executed, skipped: verdict.skipped, ignored: verdict.ignored, assetGated: Boolean(isAssetGated) } };
  if (packageEnv) Object.assign(env, testEnv({ env: packageEnv }, isAssetGated));

  // The registry question runs beside the pack (it writes only to scratch); its answer is read before the stage hands
  // the artifact on, so a version already published still refuses and nothing waits on the network before the broker job.
  const onRegistry = Promise.resolve().then(() => (deps.registryHas ?? defaultRegistryHas)({ kind, name: unit, version })).then((has) => ({ has }), (error) => ({ error }));
  const registryAnswer = async () => {
    const answer = await onRegistry;
    if (answer.error) throw answer.error;
    if (answer.has) refuse(`${unit}@${version} is already on the ${kind === "npm" ? "npm" : "crates.io"} registry; bump the version`);
  };

  const scratchRoot = deps.tmpdir ?? (kind === "npm" ? hostScratchRoot(platform, deps.exists ?? fs.existsSync) : os.tmpdir());
  const scratch = fs.mkdtempSync(path.join(scratchRoot, "rk-local-publish-"));
  const cleanup = () => fs.rmSync(scratch, { recursive: true, force: true });
  try {
    let artifactFile; const packCommands = [];
    if (kind === "npm" && unit === SWAP_HELPER_PACKAGE && platform === "darwin") {
      try { (deps.prepareSwapHelper ?? prepareSwapHelper)({ workspaceRoot, packageDir: unitPath, platform, run, env, log }); }
      catch (error) { refuse(`${error.code ? `[${error.code}] ` : ""}${error.message}`); }
      packCommands.push(`rustright cargo ${SWAP_HELPER_CARGO_ARGS.join(" ")} && codesign --verify --strict bin/darwin/rightkit-swap`);
    }
    if (kind === "npm") {
      const feedFile = path.join(workspaceRoot, "packages", "release", "rightkit-versions.json");
      if (!parsed.qualifyOnly && fs.existsSync(feedFile)) await withVersionsLock(() => (deps.stageSourceVersions ?? stageSourceVersions)([{ registry: "npm", name: unit, version }], { file: feedFile, root: workspaceRoot, log }));
      const packOut = path.join(scratch, "pack");
      fs.mkdirSync(packOut);
      const args = npmPackArgs(dir, packOut);
      packCommands.push(`pnpm ${args.join(" ")}`);
      const packed = await run("pnpm", args, { cwd: workspaceRoot, env });
      if (packed.error || packed.status !== 0) refuse(`pnpm pack failed for ${unit}\n${tail(`${packed.stdout ?? ""}\n${packed.stderr ?? ""}`)}`);
      artifactFile = path.join(packOut, tarballName(unit, version));
      if (!fs.existsSync(artifactFile)) refuse(`pnpm pack did not produce ${path.basename(artifactFile)}`);
      const checked = modules.checkNpmTarball({ file: artifactFile, name: unit, version, dir, spawn: deps.spawnSync ?? spawnSync });
      if (checked.problems.length) refuse(`${unit}: packed tarball refused:\n  - ${checked.problems.join("\n  - ")}`);
    } else {
      const packageArgs = cargoPackageArgs(unit, parsed.qualifyOnly, gateConfig?.rust?.[unit], platform);
      packCommands.push(`cargo ${packageArgs.join(" ")}`);
      const packed = await run("cargo", withCargoJobs(packageArgs, parsed.jobs), { cwd: unitPath, env });
      if (packed.error || packed.status !== 0) refuse(`cargo package failed for ${unit}\n${tail(`${packed.stdout ?? ""}\n${packed.stderr ?? ""}`)}`);
      if (parsed.qualifyOnly) steps.push({ command: `cargo ${packageArgs.join(" ")}`, ok: true });
      const metadataArgs = [...CARGO_METADATA_ARGS];
      const meta = await runCargoReadOnly(metadataArgs, { cwd: unitPath, env }, (_command, args, settings) => run("cargo", args, settings),
        (failed) => log(`[right-release] offline Cargo metadata missed cache; retrying online once\n${failed.stdout ?? ""}${failed.stderr ? `\n${failed.stderr}` : ""}`));
      const actualMetadataArgs = meta.usedOfflineFallback ? metadataArgs.filter((arg) => arg !== "--offline") : metadataArgs;
      packCommands.push(`cargo ${actualMetadataArgs.join(" ")}`);
      let targetDir;
      try { targetDir = JSON.parse(meta.stdout).target_directory; } catch {  }
      if (meta.error || meta.status !== 0 || typeof targetDir !== "string" || !path.isAbsolute(targetDir)) {
        refuse(`cannot read the Cargo target directory\n${tail(`${meta.error?.message ?? ""}\n${meta.stdout ?? ""}\n${meta.stderr ?? ""}`)}`);
      }
      artifactFile = path.join(targetDir, "package", `${unit}-${version}.crate`);
      if (!fs.existsSync(artifactFile)) refuse(`cargo package did not produce ${artifactFile}`);
    }
    await registryAnswer();
    const artifactSha256 = sha256(fs.readFileSync(artifactFile));
    let contentSha256 = null, contentExcluded = [];
    if (parsed.qualifyOnly && (git(["rev-parse", "HEAD"], workspaceRoot) !== head || git(["status", "--porcelain", "--", ...guardedPaths], workspaceRoot) !== "")) refuse("qualification inputs changed while preparing the artifact; no bundle was created");
    if (parsed.qualifyOnly) {
      fs.mkdirSync(parsed.bundleDir, { recursive: false });
      const bundledArtifact = path.join(parsed.bundleDir, path.basename(artifactFile));
      fs.copyFileSync(artifactFile, bundledArtifact, fs.constants.COPYFILE_EXCL);
      if (sha256(fs.readFileSync(bundledArtifact)) !== artifactSha256) refuse("qualification archive changed while copying");
      artifactFile = bundledArtifact;
      if (kind === "npm") {
        try { const digest = npmContentDigest(artifactFile, { exclude: exclusionsFor(unit) }); contentSha256 = digest.contentSha256; contentExcluded = Object.keys(digest.excluded).sort(); }
        catch (error) { refuse(`${unit}: cannot read the packed archive for its content digest (${error.message})`); }
      }
      yield { stage: "package", kind, name: unit, version, commit: head, artifactFile, artifactSha256, ...(contentSha256 ? { contentSha256, contentExcluded } : {}), brokerRequests: brokerRequests.splice(0) };
      if (sha256(fs.readFileSync(artifactFile)) !== artifactSha256) refuse("qualification archive changed after packaging");
    }

    const commands = [...plan.steps.map((s) => `${s.command} ${s.args.join(" ")}`), ...packCommands, ...(batch ? batch.commands : [])];
    const timestamp = (deps.now ?? (() => new Date().toISOString()))();
    const evidence = {
      schema: GATE_SCHEMA, kind, name: unit, version, commit: head, artifactSha256,
      hostPolicy: LOCAL_HOST_POLICIES[platform], hostPolicyReason: localHostPolicyReason(platform),
      runs: [{
        host: { os: platform, arch: deps.arch ?? process.arch }, commit: head, features: plan.featureLabels, artifactSha256,
        command: commands.join(" && "), operator: LOCAL_OPERATOR, timestamp,
        passed: verdict.executed, failed: 0, skipped: verdict.skipped, ignored: verdict.ignored, allowIgnored: ignoredAllowed,
        ...(configReason ? { allowIgnoredReason: configReason } : {}),
        requireAssets: env.RIGHTKIT_REQUIRE_ASSETS, assetGated: isAssetGated,
        ...(parsed.jobs === undefined ? {} : { jobs: parsed.jobs }),
        ...(batch ? { batch: structuredClone(batch.receipt) } : {}),
        steps: steps.map(({ command, ok, executed, failed, ignored, skipped, binaries }) => ({ command, ok, ...(executed === undefined ? {} : { executed, failed, ignored, skipped, binaries }) })),
      }],
    };
    const evidencePath = parsed.qualifyOnly ? path.join(parsed.bundleDir, "gate.json") : path.resolve(defaultEvidencePath(workspaceRoot, kind, unit));
    fs.mkdirSync(path.dirname(evidencePath), { recursive: true });
    fs.writeFileSync(evidencePath, `${JSON.stringify(evidence, null, 2)}\n`, { flag: parsed.qualifyOnly ? "wx" : "w" });
    log(`[right-release] wrote ${evidencePath} (artifact sha256 ${artifactSha256})`);
    const gateOptions = { kind, name: unit, version, packagePath: unitPath, evidencePath, artifactBytes: fs.readFileSync(artifactFile),
      ...(deps.git ? { git: deps.git } : {}), ...(platform === "linux" && parsed.qualifyOnly ? { directLinux: true } : {}) };
    (deps.enforceGate ?? enforcePublicationGate)(gateOptions, { write: (line) => log(line.replace(/\n$/, "")) });

    if (parsed.qualifyOnly) {
      const bundledEvidence = evidencePath;
      log(`[right-release] qualified ${unit}@${version}; bundle ${parsed.bundleDir}${kind === "cargo" ? `; publish cargo --crate ${unit} --from-evidence ${bundledEvidence}` : ""}`);
      return { kind, name: unit, version, commit: head, artifactSha256, ...(contentSha256 ? { contentSha256, contentExcluded } : {}), evidencePath: bundledEvidence, artifactFile, qualifiedOnly: true };
    }

    if (kind === "npm") {
      (deps.publishGatedTarball ?? publishGatedTarball)({ name: unit, version, tarball: artifactFile, evidencePath, workspaceRoot }, deps.publishDeps ?? {});
    } else {
      const execute = deps.cargoExecute ?? (batch ? batchCargoExecute(unit) : undefined);
      const published = await (deps.runCargoPublish ?? runCargoPublish)({ crate: unit, dryRun: false, allowDirty: false, workspaceRoot, evidence: evidencePath, trustEvidenceSteps: true, verifyOnPublish: true, offlineReadOnly: true }, execute, deps.cargoDeps ?? {});
      await withVersionsLock(() => (deps.recordPublished ?? recordPublished)({ registry: "cargo", name: published.name, version: published.version }, workspaceFeedOptions(workspaceRoot)));
    }
    log(`[right-release] published ${unit}@${version}`);
    return { kind, name: unit, version, commit: head, artifactSha256, evidencePath };
  } finally {
    cleanup();
  }
}

async function runLocalPublishBatch(parsed, deps) {
  const log = deps.log ?? ((line) => process.stdout.write(`${line}\n`));
  const { workspaceRoot, concurrency } = parsed;
  const git = deps.git ?? defaultGit;
  const readJson = deps.readJson ?? defaultReadJson;
  const run = deps.run ?? defaultRunAsync;
  const platform = assertLocalHost(deps, workspaceRoot, "cargo");
  if (platform === "linux") refuse("a Linux direct origin qualifies one unit at a time; batch publish runs on the Mac or Windows (GB-29, rightkit#1341)");

  const requested = parsed.batch.file ? parseCrateLayers((deps.readText ?? ((file) => fs.readFileSync(file, "utf8")))(parsed.batch.file)) : [parsed.batch.crates];
  const crates = requested.flat();
  const dependenciesOf = deps.batchDependencies ?? ((unit) => {
    const members = new Set(crates);
    return pathDependencyDirs(path.join(workspaceRoot, "crates", unit)).map((dir) => path.basename(dir)).filter((name) => members.has(name) && name !== unit);
  });
  const layers = parsed.batch.file ? checkCrateLayers(requested, dependenciesOf) : deriveCrateLayers(crates, dependenciesOf);

  const gateConfig = readJson(path.join(workspaceRoot, "ci", "gate.config.json")) ?? {};
  const assetGated = readJson(path.join(workspaceRoot, "ci", "asset-gated.json")) ?? {};
  const isAssetGated = (unit) => Object.hasOwn(assetGated.crates ?? {}, unit);
  const versions = new Map();
  const batchConsumerDirs = new Set();
  for (const unit of crates) {
    const dir = `crates/${unit}`;
    if (!fs.existsSync(path.join(workspaceRoot, dir))) refuse(`unit directory not found: ${path.join(workspaceRoot, dir)}`);
    const pkg = (deps.readCargoPackage ?? readCargoPackage)(path.join(workspaceRoot, dir));
    if (pkg.name !== unit) refuse(`Cargo.toml [package].name ${JSON.stringify(pkg.name)} differs from --crates entry ${unit}`);
    if (typeof pkg.version !== "string" || !pkg.version.trim()) refuse(`${unit} has no literal version`);
    versions.set(unit, pkg.version);
    const rows = localTestPlan({ kind: "cargo", unit, dir, config: gateConfig, batch: true, platform }).consumerRows ?? [];
    assertConsumerFiles(workspaceRoot, unit, rows, git);
    for (const consumerDir of consumerDirs(rows)) batchConsumerDirs.add(consumerDir);
  }
  const head = git(["rev-parse", "HEAD"], workspaceRoot);
  if (!head || !/^[0-9a-f]{40}$/.test(head)) refuse("cannot resolve HEAD");
  const tree = git(["rev-parse", "HEAD^{tree}"], workspaceRoot);
  if (!tree || !/^[0-9a-f]{40}$/.test(tree)) refuse("cannot resolve the HEAD tree");
  const dirty = git(["status", "--porcelain", "--", ...crates.map((unit) => `crates/${unit}`), ...GATE_CONFIG_FILES, ...batchConsumerDirs], workspaceRoot);
  if (dirty === null) refuse("cannot read git status for the batch");
  if (dirty !== "") refuse(`tree is not clean for the batch crates, the gate config or a consumer directory; commit first:\n${dirty}`);
  const registryHas = deps.registryHas ?? defaultRegistryHas;
  const published = (await Promise.all(crates.map(async (unit) => ((await registryHas({ kind: "cargo", name: unit, version: versions.get(unit) })) ? `${unit}@${versions.get(unit)}` : null)))).filter(Boolean);
  if (published.length) refuse(`already on the crates.io registry: ${published.join(", ")}; bump the version or remove them from the batch`);
  log(`[right-release] local publish cargo batch: ${crates.length} crate(s) in ${layers.length} layer(s) at ${head.slice(0, 12)}, concurrency ${concurrency} (local-build grant, ${LOCAL_HOST_POLICIES[platform]} policy)`);

  const env = testEnv(deps, false);
  const workspaces = {};
  const manifests = new Map();
  const readCommittedManifest = (file) => {
    if (manifests.has(file)) return manifests.get(file);
    const entry = git(["ls-tree", "--name-only", head, "--", file], workspaceRoot);
    if (entry === null) refuse(`cannot inspect committed ${file}`);
    if (entry !== "" && entry !== file) refuse(`ambiguous committed ${file}`);
    const contents = entry === "" ? null : git(["show", `${head}:${file}`], workspaceRoot);
    if (entry !== "" && contents === null) refuse(`cannot read committed ${file}`);
    manifests.set(file, contents);
    return contents;
  };
  for (const unit of crates) {
    try { workspaces[unit] = committedCargoWorkspace({ unitDir: `crates/${unit}`, read: readCommittedManifest }); }
    catch (error) { refuse(`cannot resolve committed Cargo workspace for ${unit}: ${error.message}`); }
  }
  const workspacePaths = [...new Set(Object.values(workspaces))].flatMap((workspace) => [path.posix.join(workspace, "Cargo.toml"), path.posix.join(workspace, "Cargo.lock")]);
  const workspaceDirty = git(["status", "--porcelain", "--", ...workspacePaths], workspaceRoot);
  if (workspaceDirty === null || workspaceDirty !== "") refuse(`Cargo workspace manifests or locks are not clean: ${workspaceDirty ?? "cannot read git status"}`);

  const stamp = { commit: head, tree };
  const checks = []; const commands = [];
  const batchCheck = async (name, command, args, crateNames, runEnv = env, workspace = ".") => {
    const text = `${command} ${args.join(" ")}`;
    const cwd = path.resolve(workspaceRoot, workspace);
    log(`[right-release] batch ${name}: ${text} (in ${workspace})`);
    const result = await run(command, command === "cargo" ? oneOutput(args, { platform }) : args, { cwd, env: runEnv });
    if (result.error || result.status !== 0) refuse(`batch ${name} failed (${result.error?.message ?? `exit ${result.status}`}): ${text} (in ${workspace})\n${tail(`${result.stdout ?? ""}\n${result.stderr ?? ""}`)}`);
    checks.push({ name, command: text, ok: true, ...stamp, crates: crateNames, workspace });
    commands.push(text);
  };
  for (const workspace of new Set(Object.values(workspaces))) {
    await batchCheck("fmt", "cargo", ["fmt", "--all", "--check"], crates.filter((unit) => workspaces[unit] === workspace), env, workspace);
  }
  log("[right-release] batch secret-scan: crate directories of the batch");
  const scan = deps.scanSecrets ?? scanCrateForSecrets;
  const violations = crates.flatMap((unit) => scan(path.join(workspaceRoot, "crates", unit)).map((file) => `${unit}: ${file}`));
  if (violations.length) refuse(`batch secret scan rejected: ${violations.join(", ")}`);
  const scanText = `scanCrateForSecrets ${crates.map((unit) => `crates/${unit}`).join(" ")}`;
  checks.push({ name: "secret-scan", command: scanText, ok: true, ...stamp, crates });
  commands.push(scanText);
  const featureSetsOf = (unit) => hostFeatureSets(gateConfig?.rust?.[unit], platform, "featureSets", unit) ?? [[]];
  const crossSetsOf = (unit) => crossFeatureSets(gateConfig?.rust?.[unit], platform, "featureSets", unit) ?? [[]];
  for (const layer of layers) {
    for (const invocation of batchClippyInvocations(layer, { featureSetsOf, crossSetsOf, assetGatedOf: isAssetGated, crossTargetsOf: (unit) => scopedCrossTargets(gateConfig?.rust?.[unit], platform), workspaceOf: (unit) => workspaces[unit] })) {
      await batchCheck("clippy", "cargo", invocation.args, invocation.crates, { ...testEnv(deps, invocation.assetGated), ...(invocation.env ?? {}) }, invocation.workspace);
    }
  }
  const receipt = { id: `batch-${head.slice(0, 12)}-${sha256(JSON.stringify(layers)).slice(0, 8)}`, ...stamp, crates, workspaces, checks };

  const batch = { head, tree, receipt, commands };
  const results = [];
  for (const [index, layer] of layers.entries()) {
    log(`[right-release] batch layer ${index + 1}/${layers.length}: ${layer.join(", ")}`);
    const queue = [...layer]; const failures = [];
    const worker = async () => {
      while (!failures.length && queue.length) {
        const unit = queue.shift();
        try { results.push(await publishUnit({ ...parsed, kind: "cargo", unit, batch: undefined }, deps, batch)); }
        catch (error) { failures.push({ unit, message: error.message }); }
      }
    };
    await Promise.all(Array.from({ length: Math.min(concurrency, layer.length) }, worker));
    if (failures.length) {
      const done = results.map((r) => `${r.name}@${r.version}`);
      refuse(`batch stopped in layer ${index + 1}/${layers.length}; published so far: ${done.join(", ") || "none"}\n${failures.map((f) => `- ${f.unit}: ${f.message}`).join("\n")}`);
    }
  }
  log(`[right-release] batch published ${results.length} crate(s): ${results.map((r) => `${r.name}@${r.version}`).join(", ")}`);
  return { kind: "cargo", batch: true, commit: head, tree, results };
}

const realOrSelf = (file) => { try { return fs.realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  const [kind, ...rest] = process.argv.slice(2);
  if (kind !== "npm" && kind !== "cargo") { process.stderr.write("right-release publish --local: expected npm or cargo\n"); process.exitCode = 2; }
  else runLocalPublish(kind, rest).catch((error) => { process.stderr.write(`right-release publish ${kind} --local: ${error.message}\n`); process.exitCode = 1; });
}
