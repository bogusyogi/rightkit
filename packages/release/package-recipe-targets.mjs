import { existsSync, readFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { resolveTargetRoot as cargoResolveTargetRoot } from "./cargo-target.mjs";
import { ArtifactPathError, SPLIT_TARGET_UNRESOLVED_CODE, isSplitArtifactEnv } from "./release-artifact-path.mjs";
import { defaultManagedRoots, isUnderManagedRoot } from "./managed-target-stage.mjs";
import { resolveSharedCacheRoot } from "./cache-policy.mjs";
import { NativeHelpersError, nativeHelperNestedCode, validateNativeHelpers } from "./native-helpers.mjs";
import { HelperAppsError, helperAppNestedCode, validateHelperApps } from "./helper-apps.mjs";
import { validateWinPackage, WinPackageConfigError } from "./win-package-recipe.mjs";
import { IOS_SIGNING_CONTRACT, IosPackageError, validateIosPackageConfig } from "./ios-package-recipe.mjs";
import { IosUploadError, validateIosDistribution } from "./ios-upload.mjs";
import { requiredPinsProblems } from "./required-files.mjs";

export class PackageRecipeTargetError extends Error {
  constructor(message) { super(message); this.name = "PackageRecipeTargetError"; this.code = "RK_PACKAGE_RECIPE_TARGET"; }
}

const fail = (message) => { throw new PackageRecipeTargetError(message); };
const isObject = (value) => value !== null && typeof value === "object" && !Array.isArray(value);
const rel = (appRoot, file) => path.relative(appRoot, file).split(path.sep).join("/");
const withoutRecipe = (target) => {
  if (!isObject(target) || !("recipe" in target)) return target;
  const { recipe: _ignored, ...rest } = target;
  return rest;
};
const QUIET_TAURI_ENV = { TAURI_SIGNING_PRIVATE_KEY: "", TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "" };
const RECIPE_BUILD = fileURLToPath(new URL("./recipe-build.mjs", import.meta.url));
const CREATE_MAC_UPDATER = fileURLToPath(new URL("./create-mac-updater.mjs", import.meta.url));
const PROFILE = /^[a-z][a-z0-9_-]*$/;

function relativeInside(value, label) {
  if (typeof value !== "string" || !value.trim()) fail(`${label} must be a non-empty relative path`);
  const normalized = value.replaceAll("\\", "/");
  if (path.isAbsolute(value) || /^[A-Za-z]:/.test(value) || normalized.split("/").includes("..")) fail(`${label} must be relative and stay inside the app: ${value}`);
  return normalized;
}

function commandList(value, label) {
  if (!Array.isArray(value)) fail(`${label} must be an array of { cmd, args?, cwd? }`);
  return value.map((item, index) => {
    const where = `${label}[${index}]`;
    if (!isObject(item)) fail(`${where} must be an object`);
    const unknown = Object.keys(item).filter((key) => !["cmd", "args", "cwd"].includes(key));
    if (unknown.length) fail(`${where} has unknown key(s): ${unknown.join(", ")} (allowed: cmd, args, cwd)`);
    if (typeof item.cmd !== "string" || !item.cmd.trim()) fail(`${where}.cmd must be a non-empty string`);
    if (item.args !== undefined && (!Array.isArray(item.args) || item.args.some((arg) => typeof arg !== "string"))) fail(`${where}.args must be a list of strings`);
    return { cmd: item.cmd, args: [...(item.args ?? [])], ...(item.cwd === undefined ? {} : { cwd: relativeInside(item.cwd, `${where}.cwd`) }) };
  });
}

function requiredFilesSpec(value, label) {
  if (value === undefined) return undefined;
  if (!Array.isArray(value) || !value.length || value.some((file) => typeof file !== "string" || !file.trim())) fail(`${label}.requiredFiles must be a non-empty list of app-relative file paths`);
  return value.map((file, index) => relativeInside(file, `${label}.requiredFiles[${index}]`));
}

function requiredPinsSpec(value, label) {
  if (value === undefined) return undefined;
  const problems = requiredPinsProblems(value);
  if (problems.length) fail(`${label}: ${problems.join("; ")}`);
  return value;
}

function buildExtras(spec, label, { postBuild }) {
  if (spec.profile !== undefined && (typeof spec.profile !== "string" || !PROFILE.test(spec.profile))) fail(`${label}.profile must be a Cargo profile name`);
  const tauriConfig = spec.tauriConfig === undefined ? undefined : relativeInside(spec.tauriConfig, `${label}.tauriConfig`);
  if (tauriConfig && !/\.json$/i.test(tauriConfig)) fail(`${label}.tauriConfig must be a .json file`);
  return {
    profile: spec.profile,
    tauriConfig,
    prepare: spec.prepare === undefined ? [] : commandList(spec.prepare, `${label}.prepare`),
    postBuild: !postBuild || spec.postBuild === undefined ? [] : commandList(spec.postBuild, `${label}.postBuild`),
  };
}

const buildCargoArgs = (extras, jobs) => ["--", ...(extras.profile ? ["--profile", extras.profile] : []), ...(jobs ? ["--jobs", String(jobs)] : []), "--locked"];
const configArgs = (extras, appRoot, cwd) => (extras.tauriConfig ? ["--config", path.relative(path.resolve(appRoot, cwd), path.resolve(appRoot, extras.tauriConfig)).split(path.sep).join("/")] : []);

function recipeBuildCommand({ extras, build, env, cleanup, stability, stage, timeoutMs, verifySidecars, nativeHelpers, helperApps, boundTargets, requiredFiles, requiredPins }) {
  const steps = [
    ...extras.prepare.map((step) => ({ phase: "prepare", ...step })),
    { phase: "build", cmd: build.cmd, args: build.args, cwd: build.cwd },
    ...extras.postBuild.map((step) => ({ phase: "postBuild", ...step })),
  ];
  const plan = { version: 1, steps, ...(boundTargets?.length ? { boundTargets } : {}), ...(cleanup ? { cleanup } : {}), ...(stability ? { stability } : {}), ...(stage && (stage.pre?.length || stage.post?.length) ? { stage } : {}), ...(verifySidecars ? { verifySidecars } : {}), ...(nativeHelpers ? { nativeHelpers } : {}), ...(helperApps ? { helperApps } : {}), ...(requiredFiles?.length ? { requiredFiles } : {}), ...(requiredPins ? { requiredPins } : {}) };
  return { cmd: process.execPath, args: [RECIPE_BUILD, "--plan", JSON.stringify(plan)], env, ...(timeoutMs ? { timeoutMs } : {}) };
}

export const DEFAULT_WIN_TIMEOUT_MS = 60 * 60 * 1000; // a cold compile of an app and its engine took over 20 minutes (HeardRight, 22 December 2026)
const positiveInt = (value) => Number.isInteger(value) && value > 0;

// The shared release cache's target folders are RightKit's own, like the managed roots: a package built
// outside the gate on a Mac has its Cargo target there (cache-policy.mjs resolveCacheLayout).
function sharedCacheTargetRoots(env) {
  let root;
  try { root = resolveSharedCacheRoot({ env }); } catch { return []; }
  return [path.join(root, "targets"), path.join(root, "test-targets")];
}

function targetRootMapper({ spec, appRoot, cwd, env, resolveTargetRoot, label, managedRoots = [...defaultManagedRoots(env), ...sharedCacheTargetRoots(env)], deferSplitTarget = false }) {
  const staged = new Map();
  const mapper = buildTargetRootMapper({ spec, appRoot, cwd, env, resolveTargetRoot, label, managedRoots, staged, deferSplitTarget });
  mapper.staged = staged;
  mapper.sourceOf = (declared) => staged.get(declared);
  mapper.resolve = () => staged.resolve;
  return mapper;
}

function buildTargetRootMapper({ spec, appRoot, cwd, env, resolveTargetRoot, label, managedRoots, staged, deferSplitTarget = false }) {
  const explicit = spec.cargoTargetRoot;
  if (explicit !== undefined && explicit !== true && explicit !== false && typeof explicit !== "string") fail(`${label}.cargoTargetRoot must be true or an app-relative Cargo.toml path`);
  if (deferSplitTarget && isSplitArtifactEnv(env, appRoot)) { const mapper = (declared) => declared; mapper.bound = []; return mapper; }
  if (isSplitArtifactEnv(env, appRoot)) return splitTargetRootMapper({ spec, appRoot, cwd, env, resolveTargetRoot, label });
  const envDir = typeof env.CARGO_TARGET_DIR === "string" && env.CARGO_TARGET_DIR.trim() !== "";
  if (explicit === false || (!explicit && !envDir)) return (declared) => declared;
  const manifestRel = typeof explicit === "string" ? relativeInside(explicit, `${label}.cargoTargetRoot`) : path.posix.join(cwd === "." ? "" : cwd, "src-tauri", "Cargo.toml");
  const manifest = path.resolve(appRoot, manifestRel);
  if (typeof explicit !== "string" && explicit !== true && !existsSync(manifest)) return (declared) => declared;
  let targetDir;
  try { targetDir = resolveTargetRoot(manifest, { env }); } catch (error) { fail(`${label}: cannot resolve the Cargo target directory (${error.message})`); }
  const prefix = path.posix.join(path.posix.dirname(manifestRel).replace(/^\.$/, ""), "target");
  return (declared) => {
    const normalized = String(declared).replaceAll("\\", "/");
    if (!normalized.startsWith(`${prefix}/`)) return declared;
    const moved = path.resolve(targetDir, normalized.slice(prefix.length + 1));
    const relative = path.relative(appRoot, moved).split(path.sep).join("/");
    if (relative === "" || relative.startsWith("..") || path.isAbsolute(relative) || /^[A-Za-z]:/.test(relative)) {
      if (isUnderManagedRoot(targetDir, managedRoots)) {
        if (normalized.split("/").includes("..")) fail(`${label}: ${declared} must not contain ..`);
        staged.set(normalized, { from: moved, to: normalized });
        staged.resolve = { manifest, expected: targetDir };
        return normalized;
      }
      fail(`${label}: the Cargo target directory ${targetDir} is outside the app, so ${declared} cannot be addressed by an app-relative path; point CARGO_TARGET_DIR inside the app or declare the artifact paths yourself`);
    }
    return relative;
  };
}

function splitTargetRootMapper({ spec, appRoot, cwd, env, resolveTargetRoot, label }) {
  const explicit = spec.cargoTargetRoot;
  const manifestRel = typeof explicit === "string" ? relativeInside(explicit, `${label}.cargoTargetRoot`) : path.posix.join(cwd === "." ? "" : cwd, "src-tauri", "Cargo.toml");
  const manifest = path.resolve(appRoot, manifestRel);
  if (explicit !== true && typeof explicit !== "string" && !existsSync(manifest)) return (declared) => declared;
  let targetDir;
  try { targetDir = resolveTargetRoot(manifest, { env }); } catch (error) {
    throw new ArtifactPathError(SPLIT_TARGET_UNRESOLVED_CODE, `${label}: cannot resolve the Cargo target directory of ${manifest} (${error.message}); a split never falls back to a snapshot-relative target/`);
  }
  const relativeToApp = path.relative(appRoot, targetDir);
  if (relativeToApp === "" || (!relativeToApp.startsWith("..") && !path.isAbsolute(relativeToApp))) {
    throw new ArtifactPathError(SPLIT_TARGET_UNRESOLVED_CODE, `${label}: the Cargo target directory ${targetDir} is inside the snapshot; a split binds it outside (CARGO_TARGET_DIR, row 7.09)`);
  }
  const prefix = path.posix.join(path.posix.dirname(manifestRel).replace(/^\.$/, ""), "target");
  const mapper = (declared) => {
    const normalized = String(declared).replaceAll("\\", "/");
    if (normalized !== prefix && !normalized.startsWith(`${prefix}/`)) return declared;
    if (normalized.split("/").includes("..")) fail(`${label}: ${declared} must not contain ..`);
    return path.resolve(targetDir, normalized.slice(prefix.length + 1));
  };
  mapper.bound = [targetDir];
  return mapper;
}

function winPrePackage({ extras, cwd, appRoot, triple, jobs, timeoutMs, cleanup, stability, stage, boundTargets, requiredFiles, requiredPins }) {
  const args = ["exec", "tauri", "build", "--no-bundle", "--target", triple, ...configArgs(extras, appRoot, cwd), ...buildCargoArgs(extras, jobs)];
  return recipeBuildCommand({ extras, build: { cmd: "pnpm", args, cwd }, env: QUIET_TAURI_ENV, cleanup, stability, stage, timeoutMs, boundTargets, requiredFiles, requiredPins });
}

function tauriMinimumMacos(folder) {
  let minimum = "10.13";
  for (const name of ["tauri.conf.json", "tauri.macos.conf.json"]) {
    const file = path.join(folder, name);
    const macOS = existsSync(file) ? JSON.parse(readFileSync(file, "utf8")).bundle?.macOS : undefined;
    if (macOS && "minimumSystemVersion" in macOS) minimum = macOS.minimumSystemVersion;
  }
  return minimum;
}
// The app's private dev entry point: a second Cargo package that links the app library. Built with the inputs of the app
// build it reuses that library instead of compiling it again (docs/design/SUITE-QA-ARCHITECTURE.md section 5).
function devEntrySteps(dev, { label, spec, extras, triple, cwd, env, appRoot, target }) {
  const name = (value) => typeof value === "string" && /^[A-Za-z0-9_-]+$/.test(value);
  if (!isObject(dev) || Object.keys(dev).some((key) => !["package", "bin"].includes(key)) || !name(dev.package) || !name(dev.bin)) fail(`${label} must be { package, bin }: the Cargo package and binary of the app's private dev entry point`);
  for (const key of ["tauriConfig", "features"]) if (spec[key] !== undefined) fail(`${label} does not support ${key} yet: the dev entry point must compile against the exact inputs of the app build`);
  // Cargo already keeps the dev package out of the app's own graph (it depends on the app library, and Cargo refuses a
  // cycle); this keeps its binary out of the list of shipped files.
  const shipped = JSON.stringify([target.notarize, target.sign, target.installer, target.updater, target.hardening]).match(/[^"/\\]+(?=")/g) ?? [];
  if (shipped.some((file) => file === dev.bin || file === `${dev.bin}.exe`)) fail(`${label}: ${dev.bin} is listed among the files this target signs or ships`);
  const profile = extras.profile ?? "release";
  // Cargo runs where the workspace is: the app root, or src-tauri when the app root holds no Cargo.toml.
  if (!existsSync(path.resolve(appRoot, cwd, "Cargo.toml"))) cwd = path.posix.join(cwd === "." ? "" : cwd, "src-tauri");
  return [
    { cmd: "cargo", args: ["build", "-p", dev.package, "--bin", dev.bin, "--target", triple, "--profile", profile, "--locked", "-vv"], cwd, ...(env ? { env } : {}) },
    { cmd: "node", args: [fileURLToPath(new URL("./dev-entry-check.mjs", import.meta.url)), dev.bin, triple, profile], cwd },
  ];
}
export function expandWinPackageTarget(target, { appRoot, config = {}, env = process.env, resolveTargetRoot = cargoResolveTargetRoot, managedRoots, deferSplitTarget = false }) {
  if (!target?.winPackage) return withoutRecipe(target);
  if (target.prePackage !== undefined) fail("targets.win.winPackage replaces prePackage; remove the prePackage script");
  if (target.winPackage.sidecars !== undefined) fail("targets.win.winPackage.sidecars is not supported in a right-release target: declare sidecars through externalBin or mediaSidecar, which release.mjs signs with the raw EXE");
  if (!isObject(target.winPackage)) fail("targets.win.winPackage must be an object");
  const { profile: _p, tauriConfig: _t, prepare: _pr, postBuild, jobs, timeoutMs, cleanStale, killProcesses, cargoTargetRoot: _c, devEntry, ...coreSpec } = target.winPackage;
  if (postBuild !== undefined) fail("targets.win.winPackage.postBuild is not supported: release.mjs signs the raw EXE between the build and the bundle; use prepare");
  if (jobs !== undefined && !positiveInt(jobs)) fail("targets.win.winPackage.jobs must be a positive integer (Cargo --jobs)");
  if (timeoutMs !== undefined && !positiveInt(timeoutMs)) fail("targets.win.winPackage.timeoutMs must be a positive integer (milliseconds)");
  if (cleanStale !== undefined && typeof cleanStale !== "boolean") fail("targets.win.winPackage.cleanStale must be a boolean");
  if (killProcesses !== undefined && (!Array.isArray(killProcesses) || !killProcesses.length)) fail("targets.win.winPackage.killProcesses must be a non-empty list of app-relative directories");
  const killDirs = killProcesses === undefined ? undefined : killProcesses.map((dir, index) => relativeInside(dir, `targets.win.winPackage.killProcesses[${index}]`));
  const extras = buildExtras(target.winPackage, "targets.win.winPackage", { postBuild: false });
  // A declared windows.identity is a resource the Tauri build bundles: produce it first (right-release windows-identity).
  if (isObject(config?.windows?.identity)) extras.prepare = [{ cmd: "right-release", args: ["windows-identity"] }, ...extras.prepare];
  let plan;
  try { plan = validateWinPackage({ appRoot, config, env, ...(managedRoots ? { managedRoots } : {}), target: { ...target, winPackage: coreSpec } }); } catch (error) {
    if (error instanceof WinPackageConfigError) fail(`targets.win.winPackage: ${(error.issues ?? [error.message]).join("; ")}`);
    throw error;
  }
  if (target.signingContract !== undefined && target.signingContract !== "windows-raw-exe-authenticode-before-nsis-v1") fail(`targets.win.winPackage builds an NSIS installer; signingContract must be windows-raw-exe-authenticode-before-nsis-v1, got ${target.signingContract}`);
  const cwd = rel(plan.appRoot, plan.tauriCwd) || ".";
  // Last prepare step: release.mjs signs the raw EXE between the build and the bundle, so nothing may run after the build.
  if (devEntry !== undefined) extras.prepare = [...extras.prepare, ...devEntrySteps(devEntry, { label: "targets.win.winPackage.devEntry", spec: target.winPackage, extras, triple: plan.triple, cwd, appRoot: plan.appRoot, target })];
  const override = { bundle: { createUpdaterArtifacts: false, windows: { nsis: { installMode: plan.perMachine ? "perMachine" : "currentUser" } } } };
  const mapPath = targetRootMapper({ spec: target.winPackage, appRoot: plan.appRoot, cwd, env, resolveTargetRoot, label: "targets.win.winPackage", deferSplitTarget, ...(managedRoots ? { managedRoots } : {}) });
  const managedCopy = (absolute) => {
    if (isSplitArtifactEnv(env, plan.appRoot)) return absolute;
    const to = path.posix.join(cwd === "." ? "" : cwd, "src-tauri", "target", "rightkit-managed", path.basename(absolute));
    mapPath.staged.set(to, { from: absolute, to });
    return to;
  };
  const rawExe = plan.managed.rawExe ? managedCopy(plan.rawExe) : mapPath(rel(plan.appRoot, plan.rawExe));
  const installerFile = plan.managed.installerFile ? managedCopy(plan.installerFile) : mapPath(rel(plan.appRoot, plan.installerFile));
  const cleanup = cleanStale === false && !killDirs ? undefined : { ...(cleanStale === false ? {} : { remove: [rawExe, installerFile] }), ...(killDirs ? { killProcesses: killDirs } : {}) };
  const timeout = timeoutMs ?? DEFAULT_WIN_TIMEOUT_MS;
  const rawSource = mapPath.sourceOf(rawExe);
  const installerSource = mapPath.sourceOf(installerFile);
  const prePackageStage = rawSource ? { post: [{ from: rawSource.from, to: rawExe, fresh: true }], resolve: mapPath.resolve() } : undefined;
  const packageStage = rawSource || installerSource ? {
    ...(rawSource ? { pre: [{ from: rawExe, to: rawSource.from }], verify: [{ app: rawExe, real: rawSource.from }] } : {}),
    resolve: mapPath.resolve(),
    ...(installerSource ? { post: [{ from: installerSource.from, to: installerFile, fresh: true }] } : {}),
  } : undefined;
  const bundleArgs = ["exec", "tauri", "bundle", "--bundles", "nsis", "--target", plan.triple, ...configArgs(extras, plan.appRoot, cwd), "--config", JSON.stringify(override)];
  const bundleCommand = packageStage
    ? recipeBuildCommand({ extras: { prepare: [], postBuild: [] }, build: { cmd: "pnpm", args: bundleArgs, cwd }, env: QUIET_TAURI_ENV, stage: packageStage, timeoutMs: timeout })
    : { cmd: "pnpm", args: bundleArgs, cwd, env: QUIET_TAURI_ENV, timeoutMs: timeout };
  const { winPackage, recipe: _ignoredWin, ...rest } = target;
  return {
    ...rest,
    signingContract: "windows-raw-exe-authenticode-before-nsis-v1",
    prePackage: winPrePackage({ extras, cwd, appRoot: plan.appRoot, triple: plan.triple, jobs, timeoutMs: timeout, cleanup, stability: { files: [rawExe] }, stage: prePackageStage, boundTargets: mapPath.bound, requiredFiles: requiredFilesSpec(target.requiredFiles, "targets.win"), requiredPins: requiredPinsSpec(target.requiredPins, "targets.win") }),
    package: bundleCommand,
    sign: { ...(target.sign ?? {}), prePackageFiles: [rawExe], files: [installerFile] },
    recipe: { kind: "winPackage", productName: plan.productName, updater: plan.updater },
  };
}

const MAC_KEYS = new Set(["universal", "triple", "tauriCwd", "features", "profile", "tauriConfig", "prepare", "postBuild", "cleanup", "cargoTargetRoot", "updater", "stageSidecars", "nativeHelpers", "helperApps", "prebuilt", "devEntry"]);
const MAC_TAURI_ONLY_KEYS = ["features", "profile", "tauriConfig", "tauriCwd", "stageSidecars", "cargoTargetRoot", "universal", "triple"];
const STAGE_SIDECARS_KEYS = new Set(["config", "receipt"]);
const UNIVERSAL_PREBUILT = "prebuilt";
const DEFAULT_SIDECAR_RECEIPT = "src-tauri/binaries/stage-sidecar.json";
const MAC_TRIPLES = ["aarch64-apple-darwin", "x86_64-apple-darwin"];
const MAC_CLEANUP_KEYS = new Set(["staleApps", "staleDmgVolumes", "lsclean", "killProcesses"]);

function macCleanupSpec(value) {
  if (value === undefined) return {};
  if (!isObject(value)) fail("targets.mac.macPackage.cleanup must be an object");
  const unknown = Object.keys(value).filter((key) => !MAC_CLEANUP_KEYS.has(key));
  if (unknown.length) fail(`targets.mac.macPackage.cleanup has unknown key(s): ${unknown.join(", ")} (allowed: ${[...MAC_CLEANUP_KEYS].join(", ")})`);
  for (const key of MAC_CLEANUP_KEYS) if (key !== "killProcesses" && value[key] !== undefined && typeof value[key] !== "boolean") fail(`targets.mac.macPackage.cleanup.${key} must be a boolean`);
  if (value.killProcesses !== undefined) {
    if (!Array.isArray(value.killProcesses) || !value.killProcesses.length) fail("targets.mac.macPackage.cleanup.killProcesses must be a non-empty list of app-relative directories");
    return { ...value, killProcesses: value.killProcesses.map((dir, index) => relativeInside(dir, `targets.mac.macPackage.cleanup.killProcesses[${index}]`)) };
  }
  return value;
}

function stageSidecarsSpec(value) {
  if (value === undefined || value === false) return undefined;
  if (value !== true && !isObject(value)) fail("targets.mac.macPackage.stageSidecars must be true or { config?, receipt? }");
  const spec = value === true ? {} : value;
  const unknownKeys = Object.keys(spec).filter((key) => !STAGE_SIDECARS_KEYS.has(key));
  if (unknownKeys.length) fail(`targets.mac.macPackage.stageSidecars has unknown key(s): ${unknownKeys.join(", ")} (allowed: ${[...STAGE_SIDECARS_KEYS].join(", ")})`);
  return {
    ...(spec.config === undefined ? {} : { config: relativeInside(spec.config, "targets.mac.macPackage.stageSidecars.config") }),
    receipt: spec.receipt === undefined ? DEFAULT_SIDECAR_RECEIPT : relativeInside(spec.receipt, "targets.mac.macPackage.stageSidecars.receipt"),
  };
}

export function macPackageTriple(spec) {
  return spec.triple ?? (spec.universal === false ? (process.arch === "arm64" ? "aarch64-apple-darwin" : "x86_64-apple-darwin") : "universal-apple-darwin");
}

export function macPackageStagesSidecars(spec) {
  return spec.stageSidecars !== undefined && spec.stageSidecars !== false;
}

export function expandMacPackageTarget(target, { appRoot, config = {}, env = process.env, resolveTargetRoot = cargoResolveTargetRoot, managedRoots, deferSplitTarget = false }) {
  if (!target?.macPackage) return withoutRecipe(target);
  const spec = target.macPackage;
  if (!isObject(spec)) fail("targets.mac.macPackage must be an object");
  const unknown = Object.keys(spec).filter((key) => !MAC_KEYS.has(key));
  if (unknown.length) fail(`targets.mac.macPackage has unknown key(s): ${unknown.join(", ")} (allowed: ${[...MAC_KEYS].join(", ")})`);
  const prebuilt = spec.prebuilt === true;
  if (spec.prebuilt !== undefined && typeof spec.prebuilt !== "boolean") fail("targets.mac.macPackage.prebuilt must be a boolean");
  if (prebuilt) {
    if (target.package !== undefined) fail("targets.mac.macPackage replaces package; remove the package script");
    if (!isObject(target.prePackage) || typeof target.prePackage.cmd !== "string" || !target.prePackage.cmd.trim()) fail("targets.mac.macPackage.prebuilt needs targets.mac.prePackage: the app's own command that produces notarize.app");
    const tauriOnly = MAC_TAURI_ONLY_KEYS.filter((key) => spec[key] !== undefined);
    if (tauriOnly.length) fail(`targets.mac.macPackage.prebuilt: ${tauriOnly.join(", ")} configure the Tauri build, which a prebuilt app does not run; remove them`);
  } else if (target.prePackage !== undefined || target.package !== undefined) fail("targets.mac.macPackage replaces prePackage and package; remove both scripts");
  if (typeof target.notarize?.app !== "string" || !target.notarize.app.endsWith(".app")) fail("targets.mac.macPackage needs notarize.app: the built .app path");
  if (typeof target.notarize?.file !== "string" || !target.notarize.file.endsWith(".dmg")) fail("targets.mac.macPackage needs notarize.file: the .dmg path right-release builds");
  if (target.dmg === false) fail("targets.mac.macPackage always builds a DMG; remove dmg: false");
  if (spec.universal !== undefined && typeof spec.universal !== "boolean") fail("targets.mac.macPackage.universal must be a boolean");
  if (spec.features !== undefined && (!Array.isArray(spec.features) || spec.features.some((f) => typeof f !== "string" || !/^[A-Za-z0-9_,:-]+$/.test(f)))) fail("targets.mac.macPackage.features must be Cargo feature names");
  if (spec.triple !== undefined && !MAC_TRIPLES.includes(spec.triple)) fail(`targets.mac.macPackage.triple must be one of ${MAC_TRIPLES.join(", ")}`);
  const cwd = spec.tauriCwd ?? ".";
  if (typeof cwd !== "string" || path.isAbsolute(cwd) || cwd.split(/[\\/]/).includes("..")) fail("targets.mac.macPackage.tauriCwd must be a relative path inside the app");
  const cleanupSpec = macCleanupSpec(spec.cleanup);
  if (spec.updater !== undefined && spec.updater !== true && spec.updater !== false && typeof spec.updater !== "string") fail("targets.mac.macPackage.updater must be true or an app-relative .tar.gz path");
  if (typeof spec.updater === "string" && !/\.tar\.gz$/i.test(relativeInside(spec.updater, "targets.mac.macPackage.updater"))) fail("targets.mac.macPackage.updater must end in .tar.gz");
  const triple = prebuilt ? UNIVERSAL_PREBUILT : macPackageTriple(spec);
  if (spec.triple !== undefined) {
    const wrong = [...MAC_TRIPLES, "universal-apple-darwin"].find((other) => other !== triple && target.notarize.app.replaceAll("\\", "/").split("/").includes(other));
    if (wrong) fail(`targets.mac.macPackage.triple is ${triple} but notarize.app is under ${wrong}; the built .app lives in the ${triple} directory`);
  }
  const override = { bundle: { createUpdaterArtifacts: false, macOS: { signingIdentity: null } } };
  // Tauri exports its merged minimum system version (when it has one) to Cargo. A sidecar or dev entry built without it recompiles
  // every shared C and Objective-C crate, and the app build then compiles them back.
  const minimum = tauriMinimumMacos(path.resolve(appRoot, cwd, "src-tauri"));
  const minimumEnv = minimum === null ? {} : { env: { MACOSX_DEPLOYMENT_TARGET: minimum } };
  const extras = buildExtras(spec, "targets.mac.macPackage", { postBuild: true });
  const sidecars = stageSidecarsSpec(spec.stageSidecars);
  if (sidecars) {
    extras.prepare = [{ cmd: "right-release", args: ["stage-sidecar", "--target", triple, "--if-stale", ...(sidecars.config ? ["--config", sidecars.config] : [])], ...minimumEnv }, ...extras.prepare];
  }
  let helpers;
  if (spec.nativeHelpers !== undefined) {
    try { helpers = validateNativeHelpers(spec.nativeHelpers, { label: "targets.mac.macPackage.nativeHelpers" }); } catch (error) {
      if (error instanceof NativeHelpersError) fail(error.message);
      throw error;
    }
    const thin = triple === "universal-apple-darwin" ? helpers.filter((helper) => !helper.universal) : [];
    if (prebuilt) fail("targets.mac.macPackage.prebuilt: nativeHelpers are embedded by the Tauri build recipe; a prebuilt app embeds its own helpers in its prePackage command (declare their signing in sign.nestedCode)");
    if (thin.length) fail(`targets.mac.macPackage.nativeHelpers: ${thin.map((helper) => helper.name).join(", ")} must declare universal: true (this build's triple is universal-apple-darwin)`);
    if (helpers.some((helper) => helper.kind === "app") && (typeof config?.version !== "string" || !/^\d+(\.\d+){0,2}$/.test(config.version))) fail("targets.mac.macPackage.nativeHelpers: a kind \"app\" helper needs the release config version (1-3 numeric parts) for its Info.plist");
    const collisions = Object.keys(nativeHelperNestedCode(helpers)).filter((key) => isObject(target.sign?.nestedCode) && Object.hasOwn(target.sign.nestedCode, key));
    if (collisions.length) fail(`targets.mac.macPackage.nativeHelpers: sign.nestedCode must not redeclare ${collisions.join(", ")}; declare entitlements on the helper entry`);
    if (isObject(target.sign?.entitlements) ? helpers.some((helper) => Object.hasOwn(target.sign.entitlements, helper.embed)) : false) fail("targets.mac.macPackage.nativeHelpers: sign.entitlements must not redeclare a helper's embed path; declare entitlements on the helper entry");
  }
  let helperApps;
  if (spec.helperApps !== undefined) {
    try { helperApps = validateHelperApps(spec.helperApps, { label: "targets.mac.macPackage.helperApps" }); } catch (error) {
      if (error instanceof HelperAppsError) fail(error.message);
      throw error;
    }
    const taken = [...Object.keys(target.sign?.nestedCode ?? {}), ...(helpers ?? []).map((helper) => helper.embed), ...Object.keys(isObject(target.sign?.entitlements) ? target.sign.entitlements : {})].map((key) => key.toLowerCase());
    const collisions = helperApps.filter((helper) => taken.includes(helper.to.toLowerCase()));
    if (collisions.length) fail(`targets.mac.macPackage.helperApps: ${collisions.map((helper) => helper.to).join(", ")} is declared again in sign.nestedCode, sign.entitlements or nativeHelpers; declare entitlements on the helper entry`);
    // A wildcard entitlement of the app that reaches into a helper would sign the helper's inner programs with the app's rights.
    const reaching = Object.keys(isObject(target.sign?.entitlements) ? target.sign.entitlements : {}).filter((key) => {
      const fixed = key.replace(/^\.\/+/, "").split(/[*?\[{]/)[0].toLowerCase();
      return fixed !== key.replace(/^\.\/+/, "").toLowerCase() && helperApps.some((helper) => { const to = `${helper.to.toLowerCase()}/`; return to.startsWith(fixed) || fixed.startsWith(to); });
    });
    if (reaching.length) fail(`targets.mac.macPackage.helperApps: sign.entitlements ${reaching.join(", ")} reaches inside a helper app; name the files, or keep the wildcard outside the helper`);
  }
  const args = ["exec", "tauri", "build", "--target", triple, "--bundles", "app", "--no-sign", ...configArgs(extras, appRoot, cwd), "--config", JSON.stringify(override)];
  if (spec.features?.length) args.push("--features", spec.features.join(","));
  args.push(...buildCargoArgs(extras));
  if (spec.devEntry !== undefined) {
    if (prebuilt) fail("targets.mac.macPackage.devEntry is built by the Tauri build recipe; a prebuilt app builds its own");
    // Tauri exports --config to Cargo too; it is an input of the library.
    const devTriple = triple === "universal-apple-darwin" ? (process.arch === "arm64" ? "aarch64-apple-darwin" : "x86_64-apple-darwin") : triple;
    extras.postBuild.push(...devEntrySteps(spec.devEntry, { label: "targets.mac.macPackage.devEntry", spec, extras, triple: devTriple, cwd, appRoot, target, env: { ...minimumEnv.env, TAURI_CONFIG: JSON.stringify(override) } }));
  }
  const mapPath = targetRootMapper({ spec, appRoot, cwd, env, resolveTargetRoot, label: "targets.mac.macPackage", deferSplitTarget, ...(managedRoots ? { managedRoots } : {}) });
  const app = mapPath(target.notarize.app);
  const entryFile = (entry) => (typeof entry === "string" ? entry : entry?.file);
  const declaredFiles = target.sign?.prePackageFiles ?? [target.notarize.app];
  if (!declaredFiles.some((entry) => entryFile(entry) === target.notarize.app)) fail("targets.mac.macPackage: sign.prePackageFiles must include notarize.app");
  const prePackageFiles = declaredFiles.map((entry) => (typeof entry === "string" ? mapPath(entry) : { ...entry, file: mapPath(entry.file) }));
  const appPosix = app.replaceAll("\\", "/");
  const productName = path.posix.basename(appPosix, ".app");
  const volumes = [...new Set([productName, ...(isObject(target.dmg) && typeof target.dmg.volname === "string" ? [target.dmg.volname] : [])])];
  const cleanup = cleanupSpec.staleApps || cleanupSpec.staleDmgVolumes || cleanupSpec.lsclean || cleanupSpec.killProcesses
    ? {
      ...(cleanupSpec.killProcesses ? { killProcesses: cleanupSpec.killProcesses } : {}),
      ...(cleanupSpec.staleDmgVolumes ? { dmgVolumes: volumes } : {}),
      ...(cleanupSpec.staleApps || cleanupSpec.lsclean ? { apps: { dir: path.posix.dirname(appPosix), remove: cleanupSpec.staleApps === true, unregister: cleanupSpec.lsclean === true } } : {}),
    }
    : undefined;
  const macEntries = [...mapPath.staged.values()].filter((entry) => ![...mapPath.staged.values()].some((outer) => outer !== entry && entry.to.startsWith(`${outer.to}/`)));
  const macStage = macEntries.length ? { post: macEntries.map((entry) => ({ ...entry, fresh: true })), resolve: mapPath.resolve() } : undefined;
  const requiredFiles = requiredFilesSpec(target.requiredFiles, "targets.mac");
  const requiredPins = requiredPinsSpec(target.requiredPins, "targets.mac");
  const wrapped = extras.prepare.length || extras.postBuild.length || cleanup || macStage || helpers || helperApps || requiredFiles || requiredPins;
  const forceArch = helpers && triple !== "universal-apple-darwin" ? (triple === "aarch64-apple-darwin" ? "arm64" : "x86_64") : undefined;
  const nativeHelpersPlan = helpers ? { app, helpers, ...(config?.version ? { version: config.version } : {}), ...(forceArch ? { forceArch } : {}), configuration: "release" } : undefined;
  const helperAppsPlan = helperApps ? { app, helpers: helperApps } : undefined;
  const verifySidecars = sidecars && triple === "universal-apple-darwin" ? { receipt: sidecars.receipt, target: triple } : undefined;
  const { macPackage, recipe: _ignoredMac, ...rest } = target;
  const updaterOutput = spec.updater === true ? `${productName}.app.tar.gz` : typeof spec.updater === "string" ? relativeInside(spec.updater, "targets.mac.macPackage.updater") : undefined;
  const postSign = updaterOutput === undefined ? {} : {
    postSign: [
      { cmd: process.execPath, args: [CREATE_MAC_UPDATER, "--app", app, "--output", updaterOutput] },
      ...(target.postSign === undefined ? [] : Array.isArray(target.postSign) ? target.postSign : [target.postSign]),
    ],
  };
  return {
    ...rest,
    ...postSign,
    prePackage: prebuilt
      ? (wrapped ? recipeBuildCommand({ extras, build: { cmd: target.prePackage.cmd, args: target.prePackage.args ?? [], ...(target.prePackage.cwd === undefined ? {} : { cwd: target.prePackage.cwd }) }, env: target.prePackage.env ?? {}, cleanup, stage: macStage, helperApps: helperAppsPlan, boundTargets: mapPath.bound, requiredFiles, requiredPins }) : target.prePackage)
      : wrapped ? recipeBuildCommand({ extras, build: { cmd: "pnpm", args, cwd }, env: QUIET_TAURI_ENV, cleanup, stage: macStage, verifySidecars, nativeHelpers: nativeHelpersPlan, helperApps: helperAppsPlan, boundTargets: mapPath.bound, requiredFiles, requiredPins }) : { cmd: "pnpm", args, cwd, env: QUIET_TAURI_ENV },
    sign: { ...(target.sign ?? {}), ...(helpers || helperApps ? { nestedCode: { ...(helpers ? nativeHelperNestedCode(helpers) : {}), ...(helperApps ? helperAppNestedCode(helperApps) : {}), ...(target.sign?.nestedCode ?? {}) } } : {}), prePackageFiles },
    notarize: { ...target.notarize, app, appBeforePackage: true },
    dmg: isObject(target.dmg) ? target.dmg : {},
    recipe: { kind: "macPackage", universal: triple === "universal-apple-darwin", ...(prebuilt ? { prebuilt: true } : {}), ...(helperApps ? { helperApps } : {}) },
  };
}

const IOS_TARGET_KEYS = new Set(["signed", "signingContract", "iosPackage", "artifacts", "hardening", "hardeningAllowances", "qaControlScan", "publishBlocked", "distribution", "ownershipScope", "cargoManifest", "cargoTarget", "recipe"]);

export function expandIosPackageTarget(target, { appRoot: _appRoot } = {}) {
  if (!isObject(target) || target.iosPackage === undefined) return withoutRecipe(target);
  const unknown = Object.keys(target).filter((key) => !IOS_TARGET_KEYS.has(key));
  if (unknown.length) fail(`targets.ios has unknown key(s): ${unknown.join(", ")} (allowed: ${[...IOS_TARGET_KEYS].filter((key) => key !== "recipe").join(", ")}); the iOS recipe replaces prePackage, package, sign and notarize scripts, and App Store Connect credentials never belong in a target`);
  if (target.distribution !== undefined) {
    try { validateIosDistribution(target.distribution); } catch (error) {
      if (error instanceof IosUploadError) fail(`targets.ios.${error.message.replace(/^\[[A-Z0-9_]+\] /, "")}`);
      throw error;
    }
  }
  if (target.ownershipScope !== undefined && (!Array.isArray(target.ownershipScope) || target.ownershipScope.some((entry) => typeof entry !== "string" || !entry.trim()))) fail("targets.ios.ownershipScope must be an array of repository-relative directory strings");
  if (target.cargoManifest !== undefined && (typeof target.cargoManifest !== "string" || !target.cargoManifest.endsWith("Cargo.toml"))) fail("targets.ios.cargoManifest must be an app-relative path to a Cargo.toml");
  if (target.cargoTarget !== undefined && !/^aarch64-apple-ios(-sim)?$/.test(target.cargoTarget)) fail("targets.ios.cargoTarget must be aarch64-apple-ios or aarch64-apple-ios-sim");
  if (target.signed !== true) fail("targets.ios must declare signed: true");
  if (target.signingContract !== undefined && target.signingContract !== IOS_SIGNING_CONTRACT) fail(`targets.ios.iosPackage signs with Xcode automatic signing; signingContract must be ${IOS_SIGNING_CONTRACT}, got ${target.signingContract}`);
  let spec;
  try { spec = validateIosPackageConfig(target.iosPackage); } catch (error) {
    if (error instanceof IosPackageError) fail(`targets.ios.${error.message}`);
    throw error;
  }
  const declared = (target.artifacts ?? []).map((artifact) => String(typeof artifact === "string" ? artifact : artifact?.file).replaceAll("\\", "/").replace(/^\.\//, ""));
  if (!declared.includes(spec.ipa)) fail("targets.ios.artifacts must list iosPackage.ipa so the IPA is checked and sealed");
  const { iosPackage, recipe: _ignored, ...rest } = target;
  return { ...rest, signingContract: IOS_SIGNING_CONTRACT, recipe: { kind: "iosPackage", spec } };
}

export function expandPackageRecipeTarget(target, { platform, appRoot, config, env, resolveTargetRoot, managedRoots, deferSplitTarget = false }) {
  const injected = { ...(deferSplitTarget ? { deferSplitTarget } : {}), ...(env ? { env } : {}), ...(resolveTargetRoot ? { resolveTargetRoot } : {}), ...(managedRoots ? { managedRoots } : {}) };
  if (platform === "win") return expandWinPackageTarget(target, { appRoot, config, ...injected });
  if (platform === "mac") return expandMacPackageTarget(target, { appRoot, config, ...injected });
  if (platform === "ios") return expandIosPackageTarget(target, { appRoot });
  if (target?.winPackage || target?.macPackage || target?.iosPackage) fail(`winPackage / macPackage / iosPackage are not valid on ${platform}`);
  return target;
}
