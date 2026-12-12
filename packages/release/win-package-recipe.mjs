import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { spawnSync } from "./background-process.mjs";
import { buildLaunch, BUILD_LAUNCH_REFUSED } from "./build-launch.mjs";
import { doorRefusal } from "./door.mjs";
import { resolveCommand } from "./command-resolve.mjs";
import { verifyNsisEmbeddedBinary } from "./nsis-payload.mjs";
import { resolveArtifactPath, splitArtifactContext } from "./release-artifact-path.mjs";
import { signingReceiptPath } from "./signing-receipts.mjs";
import { defaultManagedRoots, isUnderManagedRoot } from "./managed-target-stage.mjs";
import { patchTauriBundleType } from "./tauri-bundle-marker.mjs";

const TOOL_ROOT = path.dirname(fileURLToPath(import.meta.url));
const SIGN_WINDOWS = path.join(TOOL_ROOT, "sign-windows.mjs");
const SIGN_UPDATER = path.join(TOOL_ROOT, "sign-updater.mjs");

export const WIN_PACKAGE_PHASES = Object.freeze(["build", "marker", "sign-raw", "bundle", "verify", "sign-installer", "updater"]);
export const WIN_PACKAGE_DEFAULT_TRIPLE = "x86_64-pc-windows-msvc";
export const WIN_PACKAGE_CONFIG_ERROR = "RK_WIN_PACKAGE_CONFIG";
export const WIN_PACKAGE_PHASE_ERROR = "RK_WIN_PACKAGE_PHASE";

const ALLOWED_KEYS = new Set(["installer", "productName", "sidecars", "updater", "perMachine", "rawExe", "installerFile", "tauriCwd", "triple"]);

export class WinPackageConfigError extends Error {
  constructor(issues) {
    super(`invalid winPackage configuration:\n${issues.map((issue) => `- ${issue}`).join("\n")}`);
    this.name = "WinPackageConfigError";
    this.code = WIN_PACKAGE_CONFIG_ERROR;
    this.issues = issues;
  }
}

export class WinPackageRecipeError extends Error {
  constructor(phase, message, cause) {
    super(`winPackage ${phase} failed: ${message}`);
    this.name = "WinPackageRecipeError";
    this.code = WIN_PACKAGE_PHASE_ERROR;
    this.phase = phase;
    if (cause) this.cause = cause;
  }
}

function isPlainObject(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}

function relativeInside(appRoot, value, label, issues) {
  if (typeof value !== "string" || value.trim() === "" || value !== value.trim()) {
    issues.push(`${label} must be a non-empty path string without surrounding whitespace`);
    return null;
  }
  if (value.includes("\0") || path.win32.isAbsolute(value) || path.posix.isAbsolute(value)) {
    issues.push(`${label} must be relative to the app root, received ${JSON.stringify(value)}`);
    return null;
  }
  const resolved = path.resolve(appRoot, value);
  const rel = path.relative(path.resolve(appRoot), resolved);
  if (rel === "" || rel.startsWith("..") || path.isAbsolute(rel)) {
    issues.push(`${label} must stay inside the app root, received ${JSON.stringify(value)}`);
    return null;
  }
  return resolved;
}

function managedAbsolute(value, label, issues, managedRoots) {
  if (typeof value !== "string" || value.trim() === "" || value !== value.trim() || value.includes("\0")) return undefined;
  if (!(path.win32.isAbsolute(value) || path.posix.isAbsolute(value))) return undefined;
  if (value.replaceAll("\\", "/").split("/").includes("..")) { issues.push(`${label} must not contain .., received ${JSON.stringify(value)}`); return null; }
  if (!path.isAbsolute(value)) return undefined;
  if (!isUnderManagedRoot(path.dirname(value), managedRoots)) return undefined;
  return path.resolve(value);
}

export function validateWinPackage({ appRoot, config = {}, target, env = process.env, managedRoots = defaultManagedRoots(env) } = {}) {
  const issues = [];
  if (typeof appRoot !== "string" || appRoot === "") issues.push("appRoot must be a non-empty string");
  if (!isPlainObject(target)) throw new WinPackageConfigError([...issues, "target must be an object"]);
  const spec = target.winPackage;
  if (!isPlainObject(spec)) throw new WinPackageConfigError([...issues, "target.winPackage must be an object"]);
  if (target.package !== undefined) issues.push("target.winPackage and target.package are mutually exclusive; remove the package script");
  for (const key of Object.keys(spec)) if (!ALLOWED_KEYS.has(key)) issues.push(`unknown winPackage key: ${key}`);

  if (spec.installer !== "nsis") issues.push(`winPackage.installer must be "nsis", received ${JSON.stringify(spec.installer)}`);
  if (typeof spec.productName !== "string" || !/^[^\\/:*?"<>|\0-\x1f]{1,64}$/.test(spec.productName) || spec.productName !== spec.productName.trim()) {
    issues.push("winPackage.productName must be 1-64 characters with no path separators, reserved file-name characters or surrounding whitespace");
  }
  if (typeof spec.updater !== "boolean") issues.push("winPackage.updater must be true or false (no default: an updater app must not lose its signature silently)");
  if (spec.perMachine !== undefined && typeof spec.perMachine !== "boolean") issues.push("winPackage.perMachine must be a boolean when present");
  const triple = spec.triple ?? WIN_PACKAGE_DEFAULT_TRIPLE;
  if (typeof triple !== "string" || !/^[A-Za-z0-9_.-]+$/.test(triple) || !/windows/.test(triple)) issues.push(`winPackage.triple must be a Windows target triple, received ${JSON.stringify(spec.triple)}`);
  const packageManager = config.packageManager ?? "pnpm";
  if (packageManager !== "pnpm") issues.push(`winPackage runs Tauri through pnpm; config.packageManager is ${JSON.stringify(packageManager)}`);

  const rawDeclared = spec.rawExe ?? (Array.isArray(target.sign?.prePackageFiles) && target.sign.prePackageFiles.length === 1 ? target.sign.prePackageFiles[0] : undefined);
  const installerDeclared = spec.installerFile ?? (Array.isArray(target.sign?.files) && target.sign.files.length === 1 ? target.sign.files[0] : undefined);
  if (rawDeclared === undefined) issues.push("the raw EXE path is unknown: set winPackage.rawExe or exactly one target.sign.prePackageFiles entry");
  if (installerDeclared === undefined) issues.push("the installer path is unknown: set winPackage.installerFile or exactly one target.sign.files entry");
  const artifactPath = (declared, label) => {
    if (declared === undefined) return { file: null, managed: false };
    const absolute = managedAbsolute(declared, label, issues, managedRoots);
    if (absolute === null) return { file: null, managed: false };
    return absolute ? { file: absolute, managed: true } : { file: relativeInside(appRoot, declared, label, issues), managed: false };
  };
  const { file: rawExe, managed: rawExeManaged } = artifactPath(rawDeclared, "rawExe");
  const { file: installerFile, managed: installerFileManaged } = artifactPath(installerDeclared, "installerFile");
  if (rawExe && !/\.exe$/i.test(rawExe)) issues.push(`rawExe must be an .exe, received ${rawDeclared}`);
  if (installerFile && !/\.exe$/i.test(installerFile)) issues.push(`installerFile must be an .exe, received ${installerDeclared}`);
  if (rawExe && installerFile && rawExe.toLowerCase() === installerFile.toLowerCase()) issues.push("rawExe and installerFile must be different files");
  const tauriCwd = spec.tauriCwd === undefined ? path.resolve(appRoot) : relativeInside(appRoot, spec.tauriCwd, "tauriCwd", issues);

  const sidecars = [];
  if (spec.sidecars !== undefined) {
    if (!Array.isArray(spec.sidecars)) issues.push("winPackage.sidecars must be an array of relative executable paths");
    else {
      const seen = new Set();
      spec.sidecars.forEach((entry, index) => {
        const resolved = relativeInside(appRoot, entry, `sidecars[${index}]`, issues);
        if (!resolved) return;
        if (!/\.(exe|dll)$/i.test(resolved)) issues.push(`sidecars[${index}] must be an .exe or .dll, received ${entry}`);
        const key = resolved.toLowerCase();
        if (seen.has(key)) issues.push(`sidecars[${index}] duplicates an earlier entry: ${entry}`);
        else if (rawExe && key === rawExe.toLowerCase()) issues.push(`sidecars[${index}] is the raw EXE; it is signed anyway`);
        seen.add(key);
        sidecars.push(resolved);
      });
    }
  }
  if (spec.updater === true && target.updater !== undefined && !isPlainObject(target.updater)) issues.push("target.updater must be an object when winPackage.updater is true");
  if (spec.updater === false && target.updater?.artifacts !== undefined) {
    if (!Array.isArray(target.updater.artifacts)) issues.push("target.updater.artifacts must be an array");
    else if (target.updater.artifacts.length) issues.push("winPackage.updater false conflicts with updater.artifacts");
  }
  if (isPlainObject(target.updater) && Object.prototype.hasOwnProperty.call(target.updater, "keyFile")) {
    issues.push("target.updater.keyFile is not supported: updater signing keys come from the OS credential provider (rightkit-credentials, namespace rightsuite-updater-key; see protected-credentials.mjs and sign-updater.mjs), never from a key file. Remove updater.keyFile");
  }

  if (issues.length) throw new WinPackageConfigError(issues);
  return Object.freeze({
    appRoot: path.resolve(appRoot),
    productName: spec.productName,
    updater: spec.updater,
    perMachine: spec.perMachine ?? false,
    triple,
    rawExe,
    installerFile,
    managed: Object.freeze({ rawExe: rawExeManaged, installerFile: installerFileManaged }),
    sidecars: Object.freeze(sidecars),
    tauriCwd,
  });
}

export function winPackageUpdaterDisabled(rawTarget, expandedTarget) {
  return rawTarget?.winPackage?.updater === false
    && expandedTarget?.recipe?.kind === "winPackage"
    && expandedTarget.recipe.updater === false;
}

function sha256File(file, read) {
  return createHash("sha256").update(read(file)).digest("hex");
}

export function defaultWinPackageDeps({ appRoot, target, env }) {
  const runSync = (command, args, options) => spawnSync(command, args, options);
  const spawn = (command, args, options) => {
    const direct = command === "pnpm" || command === "node";
    let launch = { command, args };
    if (direct) {
      const stepEnv = options?.env ?? env;
      let planned;
      try { planned = buildLaunch(command, args, { env: stepEnv, cwd: options?.cwd ?? appRoot, exists: existsSync }); }
      catch (error) { if (error?.code === BUILD_LAUNCH_REFUSED) return { error, status: null, signal: null, stdout: "", stderr: String(error.message) }; throw error; }
      launch = planned.command === command ? { ...resolveCommand(command, args, { root: options?.cwd ?? appRoot, env: stepEnv }), ...(planned.env ? { env: planned.env } : {}) } : planned;
    }
    const shell = !direct && process.platform === "win32" && !/\.(?:exe|com)$/i.test(command);
    return runSync(launch.command, launch.args, { ...options, ...(launch.env ? { env: { ...(options?.env ?? env), ...launch.env } } : {}), shell, windowsHide: true, stdio: "inherit" });
  };
  const receiptFor = (phase) => signingReceiptPath({ appRoot, target, platform: "win", phase, stateRoot: env.RIGHT_RELEASE_STATE_ROOT });
  return {
    env,
    platform: process.platform,
    dryRun: false,
    log: (line) => console.log(line),
    spawn,
    signWindows(files, { phase, dryRun = false }) {
      if (dryRun) {
        const dry = spawn("node", [SIGN_WINDOWS, "--dry-run", ...files], { cwd: appRoot, env });
        if (dry.error || dry.status !== 0) throw new Error(`sign-windows --dry-run exited ${dry.status ?? dry.error?.message}`);
        return [];
      }
      const receipt = receiptFor(phase);
      rmSync(receipt, { force: true });
      mkdirSync(path.dirname(receipt), { recursive: true });
      const result = spawn("node", [SIGN_WINDOWS, "--receipt", receipt, ...files], { cwd: appRoot, env });
      if (result.error || result.status !== 0) throw new Error(`sign-windows exited ${result.status ?? result.error?.message}`);
      const evidence = JSON.parse(readFileSync(receipt, "utf8"));
      return evidence.files.map((item) => ({ file: path.resolve(item.file), sha256: item.after?.sha256 }));
    },
    signUpdater(file, { dryRun = false } = {}) {
      const childEnv = { ...env };
      delete childEnv.TAURI_SIGNING_PRIVATE_KEY;
      delete childEnv.TAURI_SIGNING_PRIVATE_KEY_PASSWORD;
      const result = spawn("node", [SIGN_UPDATER, "--file", file, ...(dryRun ? ["--dry-run"] : [])], { cwd: appRoot, env: childEnv });
      if (result.error || result.status !== 0) throw new Error(`sign-updater exited ${result.status ?? result.error?.message}`);
    },
    patchMarker: (file, options) => patchTauriBundleType(file, options),
    verifyEmbedded: (options) => verifyNsisEmbeddedBinary(options),
    fs: { existsSync, readFileSync, rmSync, mkdirSync },
  };
}

function locate(declared, { env, fs, split = false }) {
  if (split) return declared;
  if (fs.existsSync(declared)) return declared;
  const managed = env.RIGHT_RELEASE_ARTIFACT_DIR;
  if (managed) {
    const candidate = path.join(path.resolve(managed), path.basename(declared));
    if (fs.existsSync(candidate)) return candidate;
  }
  return declared;
}

export function runWinPackageRecipe({ appRoot, config = {}, target, deps = {} } = {}) {
  const plan = validateWinPackage({ appRoot, config, target });
  const env = deps.env ?? process.env;
  if (!deps.spawn && deps.dryRun !== true) {
    const refusal = (deps.doorRefusal ?? doorRefusal)({ cwd: plan.appRoot, env, command: "win-package-recipe", stage: "compile" });
    if (refusal) throw new WinPackageConfigError([refusal]);
  }
  const base = defaultWinPackageDeps({ appRoot: plan.appRoot, target, env });
  const d = { ...base, ...deps, env, fs: { ...base.fs, ...(deps.fs ?? {}) } };
  const { fs } = d;
  const artifactPaths = d.artifactPaths ?? splitArtifactContext({ cwd: plan.appRoot, env, target });
  const split = artifactPaths.mode === "split";
  const placed = (declared) => {
    if (!split) return declared;
    const relative = path.relative(plan.appRoot, declared).replaceAll("\\", "/");
    return resolveArtifactPath(relative.startsWith("..") || path.isAbsolute(relative) ? declared : relative, artifactPaths);
  };
  const dry = d.dryRun === true;
  const phases = [];
  const phase = (name, work) => {
    d.log(`win-package: ${name}`);
    try {
      const value = work();
      phases.push(name);
      return value;
    } catch (error) {
      if (error instanceof WinPackageRecipeError) throw error;
      throw new WinPackageRecipeError(name, error.message, error);
    }
  };
  const tauri = (args, extraEnv) => {
    if (dry) { d.log(`dry-run: pnpm exec tauri ${args.join(" ")}`); return; }
    const result = d.spawn("pnpm", ["exec", "tauri", ...args], { cwd: plan.tauriCwd, env: { ...env, ...extraEnv } });
    if (result?.error) throw new Error(`could not start tauri: ${result.error.message}`);
    if (result?.status !== 0) throw new Error(`tauri ${args[0]} exited ${result?.status ?? "without a status"}`);
  };
  const quiet = { TAURI_SIGNING_PRIVATE_KEY: "", TAURI_SIGNING_PRIVATE_KEY_PASSWORD: env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? "" };

  if (d.platform !== "win32" && !dry) throw new WinPackageRecipeError("build", `the Windows package recipe must run on Windows, not ${d.platform}`);

  const rawExe = placed(plan.rawExe);
  let raw = rawExe;
  const sidecars = [...plan.sidecars];

  phase("build", () => {
    if (!dry) fs.rmSync(rawExe, { force: true });
    tauri(["build", "--no-bundle", "--target", plan.triple, "--", "--locked"], quiet);
    if (dry) return;
    raw = locate(rawExe, { env, fs, split });
    if (!fs.existsSync(raw)) throw new Error(`tauri build did not produce the raw EXE: ${rawExe}`);
    for (const sidecar of sidecars) if (!fs.existsSync(sidecar)) throw new Error(`declared sidecar does not exist: ${sidecar}`);
  });

  const marker = phase("marker", () => (dry ? null : d.patchMarker(raw, { bundle: "nsis" })));

  const signedRaw = phase("sign-raw", () => {
    const files = [...sidecars, raw];
    const evidence = d.signWindows(files, { phase: "raw-exe", dryRun: dry });
    if (dry) return null;
    const byFile = new Map((evidence ?? []).map((item) => [path.resolve(item.file).toLowerCase(), item.sha256]));
    for (const file of files) {
      if (!/^[0-9a-f]{64}$/i.test(byFile.get(path.resolve(file).toLowerCase()) ?? "")) throw new Error(`no signed digest recorded for ${file}`);
    }
    return { sha256: byFile.get(path.resolve(raw).toLowerCase()), sidecars: Object.fromEntries(sidecars.map((file) => [file, byFile.get(path.resolve(file).toLowerCase())])) };
  });

  const installerBase = placed(plan.installerFile);
  let installer = installerBase;
  phase("bundle", () => {
    if (!dry) for (const stale of [installerBase, `${installerBase}.sig`, `${installerBase}.zip`, `${installerBase}.zip.sig`]) fs.rmSync(stale, { force: true });
    const override = { bundle: { createUpdaterArtifacts: false, windows: { nsis: { installMode: plan.perMachine ? "perMachine" : "currentUser" } } } };
    tauri(["bundle", "--bundles", "nsis", "--target", plan.triple, "--config", JSON.stringify(override)], quiet);
    if (dry) return;
    installer = locate(installerBase, { env, fs, split });
    if (!fs.existsSync(installer)) throw new Error(`tauri bundle did not produce the installer: ${installerBase}`);
  });

  const embedded = phase("verify", () => {
    if (dry) return null;
    const current = sha256File(raw, fs.readFileSync);
    if (current !== signedRaw.sha256) {
      throw new Error(`bundling rewrote the signed raw EXE: signed sha256 ${signedRaw.sha256}, on-disk sha256 ${current}; apply every byte patch before signing`);
    }
    return d.verifyEmbedded({ installer, entryName: path.basename(raw), expectedSha256: signedRaw.sha256 });
  });

  const signedInstaller = phase("sign-installer", () => {
    const evidence = d.signWindows([installer], { phase: "installer", dryRun: dry });
    if (dry) return null;
    const digest = (evidence ?? []).find((item) => path.resolve(item.file).toLowerCase() === path.resolve(installer).toLowerCase())?.sha256;
    if (!/^[0-9a-f]{64}$/i.test(digest ?? "")) throw new Error(`no signed digest recorded for ${installer}`);
    return { sha256: digest };
  });

  let updaterSignature = null;
  if (plan.updater) {
    phase("updater", () => {
      if (!dry) fs.rmSync(`${installer}.sig`, { force: true });
      d.signUpdater(installer, { dryRun: dry });
      if (dry) return;
      if (!fs.existsSync(`${installer}.sig`)) throw new Error(`sign-updater did not write ${installer}.sig`);
      updaterSignature = `${installer}.sig`;
    });
  }

  return {
    schema: 1,
    productName: plan.productName,
    dryRun: dry,
    phases,
    rawExe: { file: raw, signedSha256: signedRaw?.sha256 ?? null },
    sidecars: signedRaw?.sidecars ?? {},
    marker,
    embedded,
    installer: { file: installer, signedSha256: signedInstaller?.sha256 ?? null },
    updaterSignature,
  };
}
