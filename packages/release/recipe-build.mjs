#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import { existsSync as nodeExistsSync, readFileSync, readdirSync as nodeReaddirSync, readlinkSync as nodeReadlinkSync, realpathSync as nodeRealpathSync, rmSync as nodeRmSync, statSync as nodeStatSync } from "node:fs";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";
import { spawnSync as nodeSpawnSync } from "./background-process.mjs";
import { buildLaunch } from "./build-launch.mjs";
import { resolveTargetRoot as cargoResolveTargetRoot } from "./cargo-target.mjs";
import { buildAndEmbedNativeHelpers, validateNativeHelpers } from "./native-helpers.mjs";
import { placeHelperApps, validateHelperApps } from "./helper-apps.mjs";
import { nodeHostTriple } from "./node-host-triple.mjs";
import { requiredPinsProblem, requiredPinsProblems } from "./required-files.mjs";
import { lockedTauriArgs } from "./tauri-locked.mjs";
import { assertTargetDirUnchanged, removeFreshSources, stageArtifacts, verifySameContent } from "./managed-target-stage.mjs";

export const RECIPE_BUILD_PLAN_VERSION = 1;
export const RECIPE_PHASES = Object.freeze(["prepare", "build", "postBuild"]);

export class RecipeBuildError extends Error {
  constructor(code, message, details = {}) {
    super(message);
    this.name = "RecipeBuildError";
    this.code = code;
    this.details = details;
  }
}

const fail = (code, message, details) => { throw new RecipeBuildError(code, message, details); };
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const STEP_KEYS = new Set(["phase", "cmd", "args", "cwd", "env"]);
const PLAN_KEYS = new Set(["version", "steps", "cleanup", "stability", "stage", "verifySidecars", "nativeHelpers", "helperApps", "boundTargets", "requiredFiles", "requiredPins"]);
const VERIFY_SIDECARS_KEYS = new Set(["receipt", "target"]);
const NATIVE_HELPERS_KEYS = new Set(["app", "helpers", "version", "forceArch", "configuration"]);
const UNIVERSAL_TRIPLE = "universal-apple-darwin";
const STAGE_KEYS = new Set(["pre", "post", "verify", "resolve"]);
const STAGE_ENTRY_KEYS = new Set(["from", "to", "fresh"]);
const CLEANUP_KEYS = new Set(["remove", "apps", "dmgVolumes", "killProcesses"]);
const APPS_KEYS = new Set(["dir", "remove", "unregister"]);
const STABILITY_KEYS = new Set(["files", "intervalMs", "checks", "timeoutMs"]);
const LSREGISTER = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
const unknownKeys = (value, allowed, label, errors) => { for (const key of Object.keys(value)) if (!allowed.has(key)) errors.push(`${label}: unknown key ${JSON.stringify(key)} (allowed: ${[...allowed].join(", ")})`); };
const positiveInt = (value) => Number.isInteger(value) && value > 0;
const badVolumePrefix = (item) => typeof item !== "string" || !item.trim() || item === "." || item === ".." || item.includes("/") || item.includes("\\") || item.includes(":") || item.includes("\0");

function insideApp(value, label, errors, { strict = false, bound = [] } = {}) {
  if (typeof value !== "string" || !value.trim()) { errors.push(`${label} must be a non-empty relative path`); return undefined; }
  const normalized = value.replaceAll("\\", "/");
  if (bound.length && (path.isAbsolute(value) || /^[A-Za-z]:[\\/]/.test(value))) {
    const parts = normalized.split("/");
    const absolute = path.resolve(value);
    const under = !parts.includes("..") && bound.some((dir) => { const relative = path.relative(dir, absolute); return relative !== "" && relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative); });
    if (!under) { errors.push(`${label} is an absolute path outside every bound Cargo target (${bound.join(", ")}): ${value}`); return undefined; }
    return normalized;
  }
  if (path.isAbsolute(value) || /^[A-Za-z]:/.test(value) || normalized.split("/").includes("..")) { errors.push(`${label} must be relative and stay inside the app: ${value}`); return undefined; }
  const resolved = path.posix.normalize(normalized);
  if (strict && (resolved === "." || resolved === "./" || resolved === "")) { errors.push(`${label} must name a path strictly inside the app, not the app root: ${JSON.stringify(value)}`); return undefined; }
  if (resolved === "/" || resolved.startsWith("../") || resolved === "..") { errors.push(`${label} must name a path strictly inside the app, not the app root or an ancestor: ${JSON.stringify(value)}`); return undefined; }
  return normalized;
}

function validateBoundTargets(value, errors) {
  if (value === undefined) return undefined;
  if (!Array.isArray(value) || !value.length || value.some((dir) => typeof dir !== "string" || !path.isAbsolute(dir) || dir.replaceAll("\\", "/").split("/").includes(".."))) {
    errors.push("boundTargets must be a non-empty list of absolute directories without ..");
    return undefined;
  }
  return value.map((dir) => path.resolve(dir));
}

function validateCleanup(value, errors, bound = []) {
  if (value === undefined) return undefined;
  if (!isObject(value)) { errors.push("cleanup must be an object"); return undefined; }
  unknownKeys(value, CLEANUP_KEYS, "cleanup", errors);
  const out = {};
  if (value.remove !== undefined) {
    if (!Array.isArray(value.remove)) errors.push("cleanup.remove must be a list of relative paths");
    else out.remove = value.remove.map((item, index) => insideApp(item, `cleanup.remove[${index}]`, errors, { strict: true, bound })).filter(Boolean);
  }
  if (value.apps !== undefined) {
    if (!isObject(value.apps)) errors.push("cleanup.apps must be an object");
    else {
      unknownKeys(value.apps, APPS_KEYS, "cleanup.apps", errors);
      for (const key of ["remove", "unregister"]) if (value.apps[key] !== undefined && typeof value.apps[key] !== "boolean") errors.push(`cleanup.apps.${key} must be a boolean`);
      const dir = insideApp(value.apps.dir, "cleanup.apps.dir", errors, { strict: true, bound });
      if (dir) out.apps = { dir, remove: value.apps.remove === true, unregister: value.apps.unregister === true };
    }
  }
  if (value.killProcesses !== undefined) {
    if (!Array.isArray(value.killProcesses) || !value.killProcesses.length) errors.push("cleanup.killProcesses must be a non-empty list of relative directories");
    else out.killProcesses = value.killProcesses.map((item, index) => insideApp(item, `cleanup.killProcesses[${index}]`, errors, { strict: true, bound })).filter(Boolean);
  }
  if (value.dmgVolumes !== undefined) {
    if (!Array.isArray(value.dmgVolumes) || value.dmgVolumes.some(badVolumePrefix)) errors.push("cleanup.dmgVolumes must be a list of non-empty volume name prefixes (no path separators)");
    else out.dmgVolumes = [...value.dmgVolumes];
  }
  return out;
}

function validateStability(value, errors, bound = []) {
  if (value === undefined) return undefined;
  if (!isObject(value)) { errors.push("stability must be an object"); return undefined; }
  unknownKeys(value, STABILITY_KEYS, "stability", errors);
  for (const key of ["intervalMs", "checks", "timeoutMs"]) if (value[key] !== undefined && !positiveInt(value[key])) errors.push(`stability.${key} must be a positive integer`);
  if (!Array.isArray(value.files) || !value.files.length) { errors.push("stability.files must be a non-empty list of relative paths"); return undefined; }
  const files = value.files.map((item, index) => insideApp(item, `stability.files[${index}]`, errors, { strict: true, bound })).filter(Boolean);
  return { files, ...(value.intervalMs === undefined ? {} : { intervalMs: value.intervalMs }), ...(value.checks === undefined ? {} : { checks: value.checks }), ...(value.timeoutMs === undefined ? {} : { timeoutMs: value.timeoutMs }) };
}

function validateStage(value, errors) {
  if (value === undefined) return undefined;
  if (!isObject(value)) { errors.push("stage must be an object"); return undefined; }
  unknownKeys(value, STAGE_KEYS, "stage", errors);
  const out = {};
  const absolute = (item, label) => {
    if (typeof item !== "string" || !path.isAbsolute(item) || item.split(/[\\/]/).includes("..")) { errors.push(`${label} must be an absolute path without ..: ${JSON.stringify(item)}`); return undefined; }
    return item;
  };
  for (const [side, appKey, outerKey] of [["pre", "from", "to"], ["post", "to", "from"]]) {
    if (value[side] === undefined) continue;
    if (!Array.isArray(value[side])) { errors.push(`stage.${side} must be a list of { from, to }`); continue; }
    out[side] = value[side].map((entry, index) => {
      const label = `stage.${side}[${index}]`;
      if (!isObject(entry)) { errors.push(`${label} must be an object`); return undefined; }
      unknownKeys(entry, STAGE_ENTRY_KEYS, label, errors);
      if (entry.fresh !== undefined && typeof entry.fresh !== "boolean") errors.push(`${label}.fresh must be a boolean`);
      if (side === "pre" && entry.fresh !== undefined) errors.push(`${label}.fresh is only valid in stage.post`);
      const inner = insideApp(entry[appKey], `${label}.${appKey}`, errors, { strict: true });
      const outer = absolute(entry[outerKey], `${label}.${outerKey}`);
      if (!inner || !outer) return undefined;
      return side === "pre" ? { from: inner, to: outer } : { from: outer, to: inner, ...(entry.fresh === true ? { fresh: true } : {}) };
    }).filter(Boolean);
  }
  if (value.verify !== undefined) {
    if (!Array.isArray(value.verify)) errors.push("stage.verify must be a list of { app, real }");
    else out.verify = value.verify.map((entry, index) => {
      const label = `stage.verify[${index}]`;
      if (!isObject(entry)) { errors.push(`${label} must be an object`); return undefined; }
      unknownKeys(entry, new Set(["app", "real"]), label, errors);
      const app = insideApp(entry.app, `${label}.app`, errors, { strict: true });
      const real = absolute(entry.real, `${label}.real`);
      return app && real ? { app, real } : undefined;
    }).filter(Boolean);
  }
  if (value.resolve !== undefined) {
    if (!isObject(value.resolve)) errors.push("stage.resolve must be { manifest, expected }");
    else {
      unknownKeys(value.resolve, new Set(["manifest", "expected"]), "stage.resolve", errors);
      const manifest = absolute(value.resolve.manifest, "stage.resolve.manifest");
      const expected = absolute(value.resolve.expected, "stage.resolve.expected");
      if (manifest && expected) out.resolve = { manifest, expected };
    }
  }
  return out;
}

function validateRequiredFiles(value, errors) {
  if (value === undefined) return undefined;
  if (!Array.isArray(value) || !value.length) { errors.push("requiredFiles must be a non-empty list of app-relative file paths"); return undefined; }
  const files = value.map((file, index) => insideApp(file, `requiredFiles[${index}]`, errors, { strict: true }));
  return files.every(Boolean) ? [...new Set(files)] : undefined;
}

function validateVerifySidecars(value, errors) {
  if (value === undefined) return undefined;
  if (!isObject(value)) { errors.push("verifySidecars must be { receipt, target }"); return undefined; }
  unknownKeys(value, VERIFY_SIDECARS_KEYS, "verifySidecars", errors);
  if (value.target !== UNIVERSAL_TRIPLE) errors.push(`verifySidecars.target must be ${UNIVERSAL_TRIPLE}`);
  const receipt = insideApp(value.receipt, "verifySidecars.receipt", errors, { strict: true });
  return receipt ? { receipt, target: UNIVERSAL_TRIPLE } : undefined;
}

function validateHelperAppsSection(value, errors, bound = []) {
  if (value === undefined) return undefined;
  if (!isObject(value)) { errors.push("helperApps must be { app, helpers }"); return undefined; }
  unknownKeys(value, new Set(["app", "helpers"]), "helperApps", errors);
  const app = insideApp(value.app, "helperApps.app", errors, { strict: true, bound });
  if (app && !app.replace(/\/+$/, "").endsWith(".app")) errors.push("helperApps.app must name the .app bundle");
  let helpers;
  try { helpers = validateHelperApps(value.helpers, { label: "helperApps.helpers" }); } catch (error) { errors.push(error.message); }
  return app && helpers ? { app, helpers } : undefined;
}
function validateNativeHelpersSection(value, errors, bound = []) {
  if (value === undefined) return undefined;
  if (!isObject(value)) { errors.push("nativeHelpers must be { app, helpers, version?, forceArch?, configuration? }"); return undefined; }
  unknownKeys(value, NATIVE_HELPERS_KEYS, "nativeHelpers", errors);
  const app = insideApp(value.app, "nativeHelpers.app", errors, { strict: true, bound });
  if (app && !app.replace(/\/+$/, "").endsWith(".app")) errors.push("nativeHelpers.app must name the .app bundle");
  let helpers;
  try { helpers = validateNativeHelpers(value.helpers, { label: "nativeHelpers.helpers" }); } catch (error) { errors.push(...(error.details?.errors ?? [error.message])); }
  if (value.forceArch !== undefined && !["arm64", "x86_64"].includes(value.forceArch)) errors.push("nativeHelpers.forceArch must be arm64 or x86_64");
  if (value.configuration !== undefined && value.configuration !== "release") errors.push("nativeHelpers.configuration must be release (there is no debug build)");
  if (value.version !== undefined && (typeof value.version !== "string" || !/^\d+(\.\d+){0,2}$/.test(value.version))) errors.push("nativeHelpers.version must be 1-3 numeric parts");
  return app && helpers ? { app, helpers, ...(value.version === undefined ? {} : { version: value.version }), ...(value.forceArch ? { forceArch: value.forceArch } : {}), ...(value.configuration ? { configuration: value.configuration } : {}) } : undefined;
}

export function validateRecipePlan(plan) {
  const errors = [];
  if (!isObject(plan)) fail("RECIPE_BUILD_PLAN_INVALID", "recipe plan must be an object");
  for (const key of Object.keys(plan)) if (!PLAN_KEYS.has(key)) errors.push(`unknown key ${JSON.stringify(key)}`);
  if (plan.version !== RECIPE_BUILD_PLAN_VERSION) errors.push(`version must be ${RECIPE_BUILD_PLAN_VERSION}`);
  if (!Array.isArray(plan.steps) || !plan.steps.length) errors.push("steps must be a non-empty array");
  const steps = [];
  let lastPhase = -1;
  let builds = 0;
  for (const [index, step] of (Array.isArray(plan.steps) ? plan.steps : []).entries()) {
    const label = `steps[${index}]`;
    if (!isObject(step)) { errors.push(`${label} must be an object`); continue; }
    for (const key of Object.keys(step)) if (!STEP_KEYS.has(key)) errors.push(`${label}: unknown key ${JSON.stringify(key)} (allowed: ${[...STEP_KEYS].join(", ")})`);
    const phase = RECIPE_PHASES.indexOf(step.phase);
    if (phase < 0) errors.push(`${label}.phase must be one of ${RECIPE_PHASES.join(", ")}`);
    else if (phase < lastPhase) errors.push(`${label}: phase ${step.phase} comes after a later phase (order: ${RECIPE_PHASES.join(", ")})`);
    else lastPhase = phase;
    if (step.phase === "build") builds += 1;
    if (typeof step.cmd !== "string" || !step.cmd.trim()) errors.push(`${label}.cmd must be a non-empty string`);
    const args = step.args ?? [];
    if (!Array.isArray(args) || args.some((arg) => typeof arg !== "string")) errors.push(`${label}.args must be a list of strings`);
    const cwd = step.cwd === undefined ? undefined : insideApp(step.cwd, `${label}.cwd`, errors);
    if (step.env !== undefined && (!isObject(step.env) || Object.values(step.env).some((value) => typeof value !== "string"))) errors.push(`${label}.env must map names to strings`);
    steps.push({ phase: step.phase, cmd: step.cmd, args: Array.isArray(args) ? [...args] : [], ...(cwd ? { cwd } : {}), ...(isObject(step.env) ? { env: { ...step.env } } : {}) });
  }
  if (builds !== 1) errors.push(`exactly one build step is required, found ${builds}`);
  const boundTargets = validateBoundTargets(plan.boundTargets, errors);
  const cleanup = validateCleanup(plan.cleanup, errors, boundTargets ?? []);
  const stability = validateStability(plan.stability, errors, boundTargets ?? []);
  const stage = validateStage(plan.stage, errors);
  const verifySidecars = validateVerifySidecars(plan.verifySidecars, errors);
  const nativeHelpers = validateNativeHelpersSection(plan.nativeHelpers, errors, boundTargets ?? []);
  const helperApps = validateHelperAppsSection(plan.helperApps, errors, boundTargets ?? []);
  const requiredFiles = validateRequiredFiles(plan.requiredFiles, errors);
  const requiredPins = plan.requiredPins;
  if (requiredPins !== undefined) errors.push(...requiredPinsProblems(requiredPins));
  if (boundTargets && stage && (stage.pre?.length || stage.post?.length)) errors.push("a plan that binds Cargo targets (a door split) plans no stage copies: the build output is read and signed in place (rightkit#924 copies are zero)");
  if (errors.length) fail("RECIPE_BUILD_PLAN_INVALID", `invalid recipe plan:\n${errors.map((line) => `- ${line}`).join("\n")}`, { errors });
  return { version: RECIPE_BUILD_PLAN_VERSION, steps, ...(boundTargets ? { boundTargets } : {}), ...(cleanup ? { cleanup } : {}), ...(stability ? { stability } : {}), ...(stage ? { stage } : {}), ...(verifySidecars ? { verifySidecars } : {}), ...(nativeHelpers ? { nativeHelpers } : {}), ...(helperApps ? { helperApps } : {}), ...(requiredFiles ? { requiredFiles } : {}), ...(requiredPins ? { requiredPins } : {}) };
}

export const OWN_RIGHT_RELEASE = fileURLToPath(new URL("./cli/right-release.mjs", import.meta.url));
// cmd.exe splits a shell command line on whitespace, ; , and =, and reinterprets & | < > ^ % " ! as operators or quoting.
const SHELL_UNSAFE = /[&|<>^%"!;,=\s]/;

// pnpm sets npm_execpath to the program it runs as: a JavaScript entry (pnpm.cjs) that node must load, or, from pnpm 12's
// standalone build, a native executable that node would read as source ("Invalid or unexpected token").
export function pnpmLaunch(npmExecPath, args, execPath = process.execPath) {
  return /\.[cm]?js$/i.test(npmExecPath) ? { command: execPath, args: [npmExecPath, ...args] } : { command: npmExecPath, args: [...args] };
}

// The bundle step already has a signed executable. It must forward the JSON
// override verbatim: either pnpm.cmd or tauri.cmd can remove its quotes.
// Resolve the same CLI installed by the app, including for a nested tauriCwd.
export function windowsTauriBundle(cmd, args, cwd, platform = process.platform) {
  if (platform !== "win32" || cmd !== "pnpm" || args[0] !== "exec" || args[1] !== "tauri" || args[2] !== "bundle") return null;
  const cli = createRequire(path.resolve(cwd, "package.json")).resolve("@tauri-apps/cli/tauri.js");
  return { command: process.execPath, args: [cli, ...args.slice(2)], shell: false };
}

export function resolveLaunch({ cmd, args = [], platform = process.platform, env = process.env, execPath = process.execPath, ownRightRelease = OWN_RIGHT_RELEASE }) {
  if (cmd === "right-release") return { command: execPath, args: [ownRightRelease, ...args], shell: false };
  if (cmd === "pnpm" && ((args[0] === "exec" && args[1] === "right-release") || args[0] === "right-release")) return { command: execPath, args: [ownRightRelease, ...args.slice(args[0] === "exec" ? 2 : 1)], shell: false };
  if (cmd === "pnpm" && env.npm_execpath) {
    const absolute = platform === "win32" ? path.win32.isAbsolute(env.npm_execpath) : path.isAbsolute(env.npm_execpath);
    if (!absolute) fail("RECIPE_BUILD_LAUNCH_UNSAFE", `npm_execpath must be an absolute path (got ${JSON.stringify(env.npm_execpath)}); a relative value would be resolved through PATH and the current directory`, { cmd });
    return { ...pnpmLaunch(env.npm_execpath, args, execPath), shell: false };
  }
  if (platform === "win32" && !/\.(?:exe|com)$/i.test(cmd)) {
    if ([cmd, ...args].some((value) => SHELL_UNSAFE.test(value))) fail("RECIPE_BUILD_LAUNCH_UNSAFE", `${cmd} needs a shell on Windows and its arguments contain characters a shell would reinterpret; run the release under pnpm (npm_execpath) or name an .exe`, { cmd });
    return { command: cmd, args, shell: true };
  }
  return { command: cmd, args, shell: false };
}

const defaultSleep = (ms) => { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms); };
const defaultFs = { existsSync: nodeExistsSync, readdirSync: nodeReaddirSync, rmSync: nodeRmSync };

export function diskImageMountPoints(plistText) {
  const mounts = new Set();
  const segments = String(plistText).split("<key>image-path</key>").slice(1);
  for (const segment of segments) {
    for (const match of segment.matchAll(/<key>mount-point<\/key>\s*<string>([^<]*)<\/string>/g)) mounts.add(match[1].replaceAll("&amp;", "&"));
  }
  return mounts;
}

export function listProcessImages({ platform = process.platform, spawnSync = nodeSpawnSync, fs = {} } = {}) {
  if (platform === "darwin") {
    const out = spawnSync("ps", ["-axo", "pid=,comm="], { encoding: "utf8", windowsHide: true });
    if (out?.error || out?.status !== 0) return null;
    return String(out.stdout ?? "").split("\n").flatMap((line) => { const match = /^\s*(\d+)\s+(\/.*)$/.exec(line); return match ? [{ pid: Number(match[1]), image: match[2].trim() }] : []; });
  }
  if (platform === "linux") {
    const readdir = fs.readdirSync ?? nodeReaddirSync;
    const readlink = fs.readlinkSync ?? nodeReadlinkSync;
    let names;
    try { names = readdir("/proc"); } catch { return null; }
    return names.filter((name) => /^\d+$/.test(name)).flatMap((name) => { try { return [{ pid: Number(name), image: readlink(`/proc/${name}/exe`) }]; } catch { return []; } });
  }
  if (platform === "win32") {
    const script = 'Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath } | ForEach-Object { "$($_.ProcessId)`t$($_.ExecutablePath)" }';
    const out = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], { encoding: "utf8", windowsHide: true });
    if (out?.error || out?.status !== 0) return null;
    return String(out.stdout ?? "").split(/\r?\n/).flatMap((line) => { const match = /^(\d+)\t(.+)$/.exec(line.trim()); return match ? [{ pid: Number(match[1]), image: match[2] }] : []; });
  }
  return null;
}

export function killProcessesUnder(dirs, { platform = process.platform, log = () => {}, spawnSync = nodeSpawnSync, fs, kill = (pid, signal) => process.kill(pid, signal), sleep = defaultSleep, selfPid = process.pid } = {}) {
  const fold = (value) => (platform === "win32" ? path.win32.resolve(value).toLowerCase() : path.resolve(value));
  const inside = (image) => dirs.some((dir) => { const rel = path.relative(fold(dir), fold(image)); return rel !== "" && !rel.startsWith("..") && !path.isAbsolute(rel); });
  const images = listProcessImages({ platform, spawnSync, fs });
  if (!images) { log("recipe-build: cleanup killProcesses skipped (the process list could not be read)"); return []; }
  const hits = images.filter((item) => item.pid !== selfPid && item.pid !== process.ppid && inside(item.image));
  for (const { pid, image } of hits) {
    log(`recipe-build: cleanup stops pid ${pid} (${image})`);
    try { if (platform === "win32") spawnSync("taskkill", ["/PID", String(pid), "/T", "/F"], { windowsHide: true }); else kill(pid, "SIGTERM"); } catch (error) { if (error?.code !== "ESRCH") log(`recipe-build: cleanup could not stop pid ${pid} (${error?.message})`); }
  }
  if (hits.length && platform !== "win32") {
    sleep(2000);
    const alive = new Set((listProcessImages({ platform, spawnSync, fs }) ?? []).map((item) => item.pid));
    for (const { pid } of hits) if (alive.has(pid)) { try { kill(pid, "SIGKILL"); } catch {  } }
  }
  return hits.map((item) => item.pid);
}

export function runRecipeCleanup(cleanup, { appRoot, platform = process.platform, log = () => {}, spawnSync = nodeSpawnSync, fs = defaultFs, volumesDir = "/Volumes" } = {}) {
  const result = { removed: [], unregistered: [], detached: [], killed: [] };
  if (!cleanup) return result;
  if (cleanup.killProcesses?.length) result.killed = killProcessesUnder(cleanup.killProcesses.map((relative) => path.resolve(appRoot, relative)), { platform, log, spawnSync });
  const tool = (cmd, args) => {
    const run = spawnSync(cmd, args, { stdio: "inherit", windowsHide: true });
    const ok = !(run?.error || run?.status !== 0);
    if (!ok) log(`recipe-build: cleanup ${cmd} ${args.join(" ")} did not succeed (${run?.error?.message ?? `exit ${run?.status ?? "unknown"}`}); continuing`);
    return ok;
  };
  if (cleanup.dmgVolumes?.length && platform !== "darwin") log("recipe-build: cleanup dmgVolumes skipped (not macOS)");
  else {
    const candidatesFor = (names) => {
      const wanted = cleanup.dmgVolumes ?? [];
      return names.filter((entry) => wanted.some((volName) => entry === volName || (entry.startsWith(`${volName} `) && /^[0-9]+$/.test(entry.slice(volName.length + 1))))).sort();
    };
    let names = [];
    try { names = fs.readdirSync(volumesDir); } catch { names = []; }
    const candidates = candidatesFor(names);
    if (candidates.length) {
      const info = spawnSync("hdiutil", ["info", "-plist"], { encoding: "utf8", windowsHide: true });
      const imageMounts = info?.error || info?.status !== 0 ? null : diskImageMountPoints(String(info.stdout ?? ""));
      if (!imageMounts) log("recipe-build: cleanup dmgVolumes skipped (hdiutil info -plist failed, so no volume is confirmed to be a disk image)");
      else {
        for (const name of candidates) {
          const volume = path.posix.join(volumesDir, name);
          if (!imageMounts.has(volume)) { log(`recipe-build: cleanup leaves ${volume} (not a mounted disk image)`); continue; }
          log(`recipe-build: cleanup detach ${volume}`);
          if (tool("hdiutil", ["detach", volume]) || tool("hdiutil", ["detach", "-force", volume])) result.detached.push(name);
        }
      }
    }
  }
  if (cleanup.apps) {
    const dir = path.resolve(appRoot, cleanup.apps.dir);
    let entries = [];
    try { entries = fs.readdirSync(dir).filter((entry) => entry.toLowerCase().endsWith(".app")).sort(); } catch { entries = []; }
    for (const entry of entries) {
      const stale = path.join(dir, entry);
      const root = path.resolve(appRoot);
      const rel = path.relative(stale, root);
      if (rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel)) || (dir === root && entry.toLowerCase() === "notarize.app")) {
        fail("RECIPE_BUILD_CLEANUP_UNSAFE", `cleanup refuses ${stale}: it is, or contains, the app root ${root}`);
      }
      if (cleanup.apps.unregister) {
        if (platform !== "darwin") log("recipe-build: cleanup lsregister skipped (not macOS)");
        else if (tool(LSREGISTER, ["-u", stale])) result.unregistered.push(stale);
      }
      if (cleanup.apps.remove) {
        log(`recipe-build: cleanup remove stale app ${stale}`);
        fs.rmSync(stale, { recursive: true, force: true });
        result.removed.push(stale);
      }
    }
  }
  for (const relative of cleanup.remove ?? []) {
    const stale = path.resolve(appRoot, relative);
    if (!fs.existsSync(stale)) continue;
    log(`recipe-build: cleanup remove stale ${stale}`);
    fs.rmSync(stale, { recursive: true, force: true });
    result.removed.push(stale);
  }
  return result;
}

export function waitForStableArtifacts(stability, { appRoot, log = () => {}, statSync = nodeStatSync, sleep = defaultSleep, now = Date.now } = {}) {
  if (!stability) return [];
  const { intervalMs = 1000, checks = 2, timeoutMs = 120000 } = stability;
  const signature = (file) => { try { const stat = statSync(file); return `${stat.size}:${stat.mtimeMs}`; } catch { return null; } };
  const files = stability.files.map((relative) => path.resolve(appRoot, relative));
  const deadline = now() + timeoutMs;
  let previous = files.map(signature);
  let stable = 0;
  while (stable < checks) {
    if (now() >= deadline) fail("RECIPE_BUILD_ARTIFACT_UNSTABLE", `artifact missing or still changing after ${timeoutMs} ms: ${files.join(", ")}`, { files });
    sleep(intervalMs);
    const current = files.map(signature);
    stable = current.every((value, index) => value !== null && value === previous[index]) ? stable + 1 : 0;
    previous = current;
  }
  log(`recipe-build: artifacts stable (${files.length} file(s), ${checks} check(s) ${intervalMs} ms apart)`);
  return files;
}

// A gate-staged sidecar set is reusable only for the target it was staged for: RK_GATE_SIDECARS_TARGET is the concrete
// triple the gate staged. The step's --target ("host" or no --target is this host; "package" is decided by the recipe, so it
// always runs) must resolve to that same triple, otherwise stage-sidecar runs.
export function stagedSidecarTargetMatches(args, env, hostTriple = nodeHostTriple) {
  const staged = env.RK_GATE_SIDECARS_TARGET;
  if (typeof staged !== "string" || staged === "") return false;
  const list = args.map(String);
  const at = list.indexOf("--target");
  const requested = at < 0 ? undefined : list[at + 1];
  if (at >= 0 && (requested === undefined || requested.startsWith("--") || requested === "package")) return false;
  try { return (requested === undefined ? (env.TAURI_ENV_TARGET_TRIPLE || hostTriple()) : requested === "host" ? hostTriple() : requested) === staged; } catch { return false; }
}

export function runRecipeBuild(rawPlan, { appRoot, env = process.env, platform = process.platform, log = () => {}, spawnSync = nodeSpawnSync, fs, sleep, now, statSync, resolveTargetRoot = cargoResolveTargetRoot, door = buildLaunch, hostTriple = nodeHostTriple } = {}) {
  if (typeof appRoot !== "string" || !path.isAbsolute(appRoot)) fail("RECIPE_BUILD_PLAN_INVALID", "appRoot must be an absolute path");
  const plan = validateRecipePlan(rawPlan);
  const done = [];
  const cleaned = runRecipeCleanup(plan.cleanup, { appRoot, platform, log, spawnSync, ...(fs ? { fs } : {}) });
  let stable = [];
  let staged = [];
  let nativeHelpers = null;
  let helperApps = null;
  const stagePost = plan.stage?.post ?? [];
  const resolveEntry = (entry, appKey) => ({ ...entry, [appKey]: path.resolve(appRoot, entry[appKey]) });
  for (const [index, step] of plan.steps.entries()) {
    const verifyReal = (what) => { for (const entry of plan.stage?.verify ?? []) verifySameContent({ app: path.resolve(appRoot, entry.app), real: entry.real }, { what, ...(fs ? { fs } : {}) }); };
    const checkDir = (what) => { if (plan.stage?.resolve) assertTargetDirUnchanged(plan.stage.resolve, resolveTargetRoot, { what }); };
    if (step.phase === "build" && plan.stage) {
      checkDir("before the build step");
      removeFreshSources(stagePost, { ...(fs ? { fs } : {}), log });
      staged = stageArtifacts((plan.stage.pre ?? []).map((entry) => resolveEntry(entry, "from")), { ...(fs ? { fs } : {}), log, requireParent: true });
      verifyReal("after the copy-back, before the build step");
    }
    if (step.phase === "build" && plan.requiredFiles) {
      const missing = plan.requiredFiles.filter((file) => { try { return !(fs?.statSync ?? nodeStatSync)(path.resolve(appRoot, file)).isFile(); } catch { return true; } });
      if (missing.length) fail("RECIPE_BUILD_REQUIRED_FILES_MISSING", `required files are missing after the prepare steps (${missing.length}): ${missing.join(", ")}; the build is invalid without them`, { missing });
    }
    if (step.phase === "build" && plan.requiredPins) {
      const problem = requiredPinsProblem(appRoot, plan.requiredPins);
      if (problem) fail("RECIPE_BUILD_REQUIRED_PINS_MISMATCH", `the build is invalid: ${problem}`);
    }
    if (step.phase === "build" && plan.verifySidecars) verifyUniversalSidecars(plan.verifySidecars, { appRoot, spawnSync, env, log, ...(fs?.readFileSync ? { readFile: fs.readFileSync } : {}) });
    const prepareKind = step.phase === "prepare" ? ((step.args ?? []).map(String).includes("web-build") ? "web-build" : (step.args ?? []).map(String).includes("stage-sidecar") ? "stage-sidecar" : null) : null;
    const stagedRoot = prepareKind === "web-build" ? env.RK_GATE_WEB_BUILT : prepareKind === "stage-sidecar" ? env.RK_GATE_SIDECARS_STAGED : null;
    if (prepareKind && typeof stagedRoot === "string" && stagedRoot) {
      let same = false;
      try { same = nodeRealpathSync.native(stagedRoot) === nodeRealpathSync.native(appRoot); } catch { same = path.resolve(stagedRoot) === path.resolve(appRoot); }
      if (same && prepareKind === "stage-sidecar") same = stagedSidecarTargetMatches(step.args ?? [], env, hostTriple);
      if (same) { log(`recipe-build: [prepare] ${prepareKind} skipped; the gate already staged it for this run`); done.push({ phase: step.phase, cmd: step.cmd, status: 0, skipped: "gate-staged" }); continue; }
    }
    const stepArgs = lockedTauriArgs(step.args, env);
    const cwd = path.resolve(appRoot, step.cwd ?? ".");
    const launch = windowsTauriBundle(step.cmd, stepArgs, cwd, platform) ?? resolveLaunch({ cmd: step.cmd, args: stepArgs, platform, env });
    const stepEnv = { ...env, ...(step.env ?? {}) };
    log(`recipe-build: [${step.phase}] ${step.cmd} ${step.args.join(" ")}`.trimEnd());
    const own = launch.command === process.execPath && launch.args[0] === OWN_RIGHT_RELEASE;
    const routed = own ? null : door(step.cmd, stepArgs, { env: stepEnv, stepEnv: step.env, platform, cwd, exists: (fs?.existsSync ?? nodeExistsSync) });
    if (routed?.signingEnvDropped?.length) log(`recipe-build: ${routed.signingEnvDropped.join(", ")} suppresses signing in a direct session and is not forwarded to the broker (GB-06: signing material never rides an adapter request); this carried step runs unsigned and the seal is made outside the broker`);
    const passthrough = !routed || (routed.command === step.cmd && routed.args.length === stepArgs.length && routed.args.every((a, i) => a === stepArgs[i]));
    const run = passthrough ? launch : { command: routed.command, args: routed.args, shell: false };
    // A shell launch on Windows lets cmd.exe search the step's cwd before PATH; this variable stops that search.
    const noCwdSearch = run.shell && platform === "win32" ? { NoDefaultCurrentDirectoryInExePath: "1" } : {};
    const result = spawnSync(run.command, run.args, { cwd, env: { ...stepEnv, ...noCwdSearch, ...(!passthrough && routed.env ? routed.env : {}) }, stdio: "inherit", shell: run.shell, windowsHide: true });
    if (result?.error || result?.status !== 0) {
      fail("RECIPE_BUILD_STEP_FAILED", `recipe-build ${step.phase} step ${index} (${step.cmd}) failed (${result?.error?.message ?? `exit ${result?.status ?? result?.signal ?? "unknown"}`}); later steps were not run`, { phase: step.phase, index, cmd: step.cmd, status: result?.status ?? null });
    }
    done.push({ phase: step.phase, cmd: step.cmd, status: 0 });
    if (step.phase === "build" && plan.stage) { verifyReal("after the build step"); checkDir("after the build step"); }
    if (step.phase === "build" && stagePost.length) waitForStableArtifacts({ ...(plan.stability ?? {}), files: stagePost.map((entry) => entry.from).filter((file) => (fs?.existsSync ?? nodeExistsSync)(file)) }, { appRoot, log, ...(sleep ? { sleep } : {}), ...(now ? { now } : {}), ...(statSync ? { statSync } : {}) });
    if (step.phase === "build" && stagePost.length) staged.push(...stageArtifacts(stagePost.map((entry) => resolveEntry(entry, "to")), { ...(fs ? { fs } : {}), log }));
    if (step.phase === "build") stable = waitForStableArtifacts(plan.stability, { appRoot, log, ...(sleep ? { sleep } : {}), ...(now ? { now } : {}), ...(statSync ? { statSync } : {}) });
    if (step.phase === "build" && plan.nativeHelpers) {
      const section = plan.nativeHelpers;
      nativeHelpers = buildAndEmbedNativeHelpers({ appRoot, app: path.resolve(appRoot, section.app), helpers: section.helpers, version: section.version, forceArch: section.forceArch, configuration: section.configuration ?? "release", env, spawn: spawnSync, log, ...(fs ? { fs } : {}) });
    }
    if (step.phase === "build" && plan.helperApps) helperApps = placeHelperApps({ appRoot, app: path.resolve(appRoot, plan.helperApps.app), helpers: plan.helperApps.helpers, run: spawnSync, log });
  }
  return { steps: done, cleaned, stable, staged, nativeHelpers, helperApps };
}

export function verifyUniversalSidecars(section, { appRoot, spawnSync = nodeSpawnSync, readFile = readFileSync, env = process.env, log = () => {} } = {}) {
  const receiptFile = path.resolve(appRoot, section.receipt);
  let receipt;
  try { receipt = JSON.parse(readFile(receiptFile, "utf8")); } catch (error) { fail("RECIPE_BUILD_SIDECAR_NOT_UNIVERSAL", `cannot read the stage-sidecar receipt ${section.receipt} (${error.message}); stageSidecars must run before the build`); }
  if (!isObject(receipt) || !Array.isArray(receipt.files)) fail("RECIPE_BUILD_SIDECAR_NOT_UNIVERSAL", `${section.receipt} is not a stage-sidecar receipt`);
  if (receipt.target !== section.target) fail("RECIPE_BUILD_SIDECAR_NOT_UNIVERSAL", `${section.receipt} was staged for ${receipt.target}, not ${section.target}`);
  const checked = [];
  for (const file of receipt.files.filter((item) => item?.externalBin === true)) {
    if (typeof file.path !== "string" || !file.path.endsWith(`-${UNIVERSAL_TRIPLE}`)) fail("RECIPE_BUILD_SIDECAR_NOT_UNIVERSAL", `externalBin ${file.name} is staged as ${file.path}, not <name>-${UNIVERSAL_TRIPLE}`);
    const absolute = path.resolve(appRoot, file.path);
    if (path.relative(appRoot, absolute).startsWith("..")) fail("RECIPE_BUILD_SIDECAR_NOT_UNIVERSAL", `externalBin ${file.name} path escapes the app: ${file.path}`);
    const result = spawnSync("lipo", ["-archs", absolute], { cwd: appRoot, env, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    const archs = String(result?.stdout ?? "").trim().split(/\s+/).filter(Boolean).sort();
    if (result?.error || result?.status !== 0 || archs.join(" ") !== "arm64 x86_64") fail("RECIPE_BUILD_SIDECAR_NOT_UNIVERSAL", `externalBin ${file.path} must hold exactly arm64 and x86_64, lipo -archs reports ${JSON.stringify(archs.join(" "))}${result?.error ? ` (${result.error.message})` : ""}`, { file: file.path, archs });
    checked.push(file.path);
  }
  log(`recipe-build: universal sidecars verified (${checked.length} externalBin file(s))`);
  return checked;
}

export function parseRecipeBuildArgs(argv) {
  const opts = { plan: undefined, planFile: undefined, appRoot: undefined };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--plan" || arg === "--plan-file" || arg === "--app-root") {
      const value = argv[i + 1];
      if (value === undefined || (arg !== "--plan" && value.startsWith("--"))) throw new Error(`${arg} needs a value`);
      opts[arg === "--plan" ? "plan" : arg === "--plan-file" ? "planFile" : "appRoot"] = value;
      i += 1;
    } else throw new Error(`unknown recipe-build argument: ${arg}`);
  }
  if ((opts.plan === undefined) === (opts.planFile === undefined)) throw new Error("recipe-build needs exactly one of --plan <json> or --plan-file <path>");
  return opts;
}

export function expandRecipeBuildCommands(command, { root = process.cwd(), readFile = readFileSync, depth = 0 } = {}) {
  if (command === undefined || command === null) return [];
  const parts = typeof command === "string"
    ? (command.match(/"[^"]*"|'[^']*'|[^\s"']+/g) ?? []).map((token) => token.replace(/^["']|["']$/g, ""))
    : [command?.cmd, ...(command?.args ?? [])].filter((value) => value !== undefined).map(String);
  const at = parts.findIndex((part) => path.basename(part.replaceAll("\\", "/")) === "recipe-build.mjs" || part === "recipe-build");
  if (at < 0) return [command];
  const rest = parts.slice(at + 1);
  if (!rest.some((arg) => arg === "--plan" || arg === "--plan-file")) return [command];
  if (depth >= 3) fail("RECIPE_BUILD_PLAN_INVALID", "recipe-build plans are nested too deeply to scan");
  let plan;
  try {
    const opts = parseRecipeBuildArgs(rest);
    const text = opts.plan ?? readFile(path.resolve(path.resolve(root, opts.appRoot ?? "."), opts.planFile), "utf8");
    plan = validateRecipePlan(JSON.parse(text));
  } catch (error) {
    if (error instanceof RecipeBuildError) throw error;
    fail("RECIPE_BUILD_PLAN_INVALID", `cannot scan the recipe-build command (${error.message}); every step must be visible to the forbidden-feature scan`);
  }
  const steps = plan.steps.map(({ cmd, args, env }) => ({ cmd, args, ...(env ? { env } : {}) }));
  return [command, ...steps.flatMap((step) => expandRecipeBuildCommands(step, { root, readFile, depth: depth + 1 }))];
}

async function main() {
  const opts = parseRecipeBuildArgs(process.argv.slice(2));
  const appRoot = path.resolve(opts.appRoot ?? process.cwd());
  let text = opts.plan;
  if (text === undefined) {
    const { readFileSync } = await import("node:fs");
    text = readFileSync(path.resolve(appRoot, opts.planFile), "utf8");
  }
  let plan;
  try { plan = JSON.parse(text); } catch (error) { throw new RecipeBuildError("RECIPE_BUILD_PLAN_INVALID", `the plan is not JSON: ${error.message}`); }
  runRecipeBuild(plan, { appRoot, log: (line) => console.log(line) });
}

if (invokedDirectly(import.meta.url)) {
  main().catch((error) => { console.error(`right-release recipe-build: ${error.code ? `[${error.code}] ` : ""}${error.message}`); process.exitCode = 1; });
}
