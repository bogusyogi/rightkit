import { createHash } from "node:crypto";
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmdirSync, rmSync } from "node:fs";
import path from "node:path";
import { realHostPaths } from "./managed-roots.mjs";
import { RELEASE_CHILD_TIMEOUT_MS, releaseChildSync as defaultSpawnSync } from "./release-child.mjs";
import { detachWithRetrySync } from "./hdiutil-detach.mjs";
import { mountPointsFromAttach, parsePlist } from "./install-app.mjs";
import { mainExecutableName } from "./mac-bundle-signing.mjs";
import { preparePayloadCopy } from "./qa-payload-copy.mjs";

export const QA_ALLOW_INSTALL_ENV = "RIGHT_RELEASE_QA_ALLOW_INSTALL";

export class InstalledQaError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "InstalledQaError";
    this.code = code;
  }
}

const lower = (name) => String(name).toLowerCase();
const sha256File = (file) => createHash("sha256").update(readFileSync(file)).digest("hex");
const baseName = (value) => path.win32.basename(String(value ?? ""));

export function hashAppExecutables({ installedApp, installedDir, platform }) {
  if (platform === "mac") {
    const macOsDir = installedApp ? path.join(installedApp, "Contents", "MacOS") : null;
    if (!macOsDir || !existsSync(macOsDir)) return [];
    const out = [];
    for (const entry of readdirSync(macOsDir).sort()) {
      const full = path.join(macOsDir, entry);
      if (lstatSync(full).isFile()) out.push({ name: entry, sha256: sha256File(full) });
    }
    // Nested bundles (login items, helpers, XPC services) ship executables too; each is named by its path under Contents.
    const contents = path.dirname(macOsDir);
    const walk = (dir) => {
      for (const entry of readdirSync(dir).sort()) {
        const full = path.join(dir, entry);
        if (full === macOsDir || !lstatSync(full).isDirectory()) continue;
        if (entry === "MacOS" && path.basename(dir) === "Contents") {
          for (const file of readdirSync(full).sort()) {
            const exe = path.join(full, file);
            if (lstatSync(exe).isFile()) out.push({ name: path.relative(contents, exe).split(path.sep).join("/"), sha256: sha256File(exe) });
          }
        } else walk(full);
      }
    };
    walk(contents);
    return out;
  }
  // Windows: every packaged executable in the install folder (the app and its sidecars), so the receipt covers all of them. The one
  // file is the fallback only when there is no install folder to walk.
  if (!installedDir || !existsSync(installedDir)) {
    if (installedApp && existsSync(installedApp) && lstatSync(installedApp).isFile()) return [{ name: path.basename(installedApp), sha256: sha256File(installedApp) }];
    return [];
  }
  const out = [];
  for (const entry of readdirSync(installedDir).sort()) {
    if (!lower(entry).endsWith(".exe") || lower(entry) === "uninstall.exe") continue;
    const full = path.join(installedDir, entry);
    if (lstatSync(full).isFile()) out.push({ name: entry, sha256: sha256File(full) });
  }
  return out;
}

function entriesFromBoundBinary(node) {
  if (!node || typeof node !== "object") return [];
  if (Array.isArray(node.executables)) {
    return node.executables.map((item) => ({ name: baseName(item?.name ?? item?.path), sha256: item?.sha256 }));
  }
  if (typeof node.sha256 === "string" && (node.name || node.path)) {
    return [{ name: baseName(node.name ?? node.path), sha256: node.sha256 }];
  }
  return [];
}

/**
 * Extracts launched executable entries from rightkit-qa evidence.identity without collapsing
 * duplicate basenames, so testedAppProblem checks every single raw entry.
 */
export function launchedExecutablesFromEvidence(evidence) {
  const identity = evidence?.identity;
  if (!identity || typeof identity !== "object") return [];
  if (Array.isArray(identity.launched) && identity.launched.length) {
    return identity.launched.map((item) => ({ name: baseName(item?.name ?? item?.path), sha256: item?.sha256 }));
  }
  const ui = entriesFromBoundBinary(identity.ui);
  if (ui.length) return ui;
  return entriesFromBoundBinary(identity.engine);
}

export function selectSealedInstaller({ files, platform }) {
  const names = (files ?? []).map((file) => file.name);
  const pick = platform === "win"
    ? names.filter((name) => lower(name).endsWith(".exe") && lower(name).includes("setup"))
    : names.filter((name) => lower(name).endsWith(".dmg"));
  if (pick.length !== 1) {
    throw new InstalledQaError("INSTALLED_QA_ARTIFACT", `installed QA needs exactly one sealed ${platform === "win" ? "NSIS setup .exe" : ".dmg"}; found ${pick.length}${pick.length ? ` (${pick.join(", ")})` : ""}`);
  }
  return pick[0];
}

export function assertWindowsInstallAllowed(env = process.env) {
  const ci = env.GITHUB_ACTIONS === "true" && env.RUNNER_ENVIRONMENT === "github-hosted";
  if (ci || env[QA_ALLOW_INSTALL_ENV] === "1") return;
  throw new InstalledQaError("INSTALLED_QA_INSTALL_NOT_ALLOWED", `running the sealed NSIS installer registers the app for the current user; run it on a VM or throwaway host and set ${QA_ALLOW_INSTALL_ENV}=1 (never on a machine holding real app data)`);
}

const describe = (result) => `${result?.stderr ?? ""}${result?.stdout ?? ""}`.trim() || result?.error?.message || `exit ${result?.status}`;

/** The executable the bundle's CFBundleExecutable names, or null when there is no such file. */
function macBinary(app) {
  const binary = path.join(app, "Contents", "MacOS", mainExecutableName(app));
  return lstatSync(binary, { throwIfNoEntry: false })?.isFile() ? binary : null;
}

// Where this image is mounted now, by hdiutil info: an attach that ran into its limit may have mounted it all the same.
function mountsOfImage({ spawn, dmg }) {
  const info = spawn("/usr/bin/hdiutil", ["info", "-plist"], { encoding: "utf8", windowsHide: true, maxBuffer: 16 * 1024 * 1024, timeout: RELEASE_CHILD_TIMEOUT_MS.quick });
  if (info.status !== 0) return [];
  const real = (file) => { try { return realpathSync(file); } catch { return file; } };
  const wanted = real(dmg);
  let images;
  try { images = parsePlist(info.stdout)?.images; } catch { return []; }
  if (!Array.isArray(images)) return [];
  return images
    .filter((image) => typeof image?.["image-path"] === "string" && real(image["image-path"]) === wanted)
    .flatMap((image) => (image["system-entities"] ?? []).map((entity) => entity?.["mount-point"]))
    .filter((mount) => typeof mount === "string" && mount.length > 0);
}

function prepareMac({ sealedDir, name, tmpdir, spawn, log }) {
  const dmg = path.join(sealedDir, name);
  const mountRoot = mkdtempSync(path.join(tmpdir, "right-qa-dmg-"));
  let mountPoint = null;
  let attachFailed = false;
  const cleanup = () => {
    const mounts = new Set([mountPoint, ...(attachFailed ? mountsOfImage({ spawn, dmg }) : [])].filter(Boolean));
    for (const mount of mounts) {
      const out = detachWithRetrySync({ mount, log, detach: (args) => spawn("/usr/bin/hdiutil", args, { encoding: "utf8", windowsHide: true, timeout: RELEASE_CHILD_TIMEOUT_MS.quick }) });
      if (!out.ok) log({ event: "installed-qa-detach-failed", mount });
    }
    mountPoint = null;
    try { rmSync(mountRoot, { recursive: true, force: true }); } catch {  }
  };
  const attached = spawn("/usr/bin/hdiutil", ["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountrandom", mountRoot, "-plist", dmg], { encoding: "utf8", windowsHide: true, maxBuffer: 16 * 1024 * 1024, timeout: RELEASE_CHILD_TIMEOUT_MS.quick });
  if (attached.status !== 0) { attachFailed = true; cleanup(); throw new InstalledQaError("INSTALLED_QA_MOUNT", `hdiutil attach failed for ${name}: ${describe(attached)}`); }
  let mounts;
  try { mounts = mountPointsFromAttach(attached.stdout); } catch (error) { cleanup(); throw new InstalledQaError("INSTALLED_QA_MOUNT", `cannot read hdiutil attach output for ${name}: ${error.message}`); }
  if (!mounts.length) { cleanup(); throw new InstalledQaError("INSTALLED_QA_MOUNT", `${name} attached but exposed no mount point`); }
  mountPoint = mounts[0];
  const apps = [];
  for (const mount of mounts) for (const entry of readdirSync(mount)) if (entry.endsWith(".app")) apps.push(path.join(mount, entry));
  if (apps.length !== 1) { cleanup(); throw new InstalledQaError("INSTALLED_QA_APP", `expected exactly one .app in ${name}; found ${apps.length}`); }
  log({ event: "installed-qa-mounted", dmg: name, mount: mountPoint, app: apps[0] });
  return { kind: "dmg", installedApp: apps[0], installedDir: mountPoint, binary: macBinary(apps[0]), cleanup };
}

/**
 * The app's own executable among the installed ones. One executable is the app. With sidecars beside it (Tauri externalBin), the app is
 * the first `mainExe` hint (a file name or path; case ignored) that names exactly one of them; with no match there is none.
 */
export function pickMainExe(exes, mainExe = null) {
  if (exes.length === 1) return exes[0];
  for (const hint of (Array.isArray(mainExe) ? mainExe : [mainExe])) {
    const want = lower(baseName(hint));
    if (!want) continue;
    const hits = exes.filter((entry) => lower(entry) === want);
    if (hits.length === 1) return hits[0];
  }
  return null;
}

export function checkWindowsQaInstall({ env, tmpdir, installDir }) {
  assertWindowsInstallAllowed(env);
  if (installDir == null) return;
  if (typeof installDir !== "string" || !path.isAbsolute(installDir)) throw new InstalledQaError("INSTALLED_QA_INSTALL_DIR", "install directory must be absolute");
  if (!path.resolve(installDir).toLowerCase().startsWith(path.resolve(tmpdir).toLowerCase() + path.sep) && env[QA_ALLOW_INSTALL_ENV] !== "1") {
    throw new InstalledQaError("INSTALLED_QA_INSTALL_DIR", `install directory ${installDir} is outside the throwaway root and ${QA_ALLOW_INSTALL_ENV}=1 is not set`);
  }
  if (lstatSync(installDir, { throwIfNoEntry: false })) {
    throw new InstalledQaError("INSTALLED_QA_INSTALL_DIR", `refusing to install over or clean up an existing path: ${installDir}. Use a fresh QA directory`);
  }
}

function prepareWindows({ sealedDir, name, tmpdir, spawn, log, env, installDir, mainExe }) {
  checkWindowsQaInstall({ env, tmpdir, installDir });
  const installer = path.join(sealedDir, name);
  const root = mkdtempSync(path.join(tmpdir, "right-qa-nsis-"));
  const target = installDir ?? path.join(root, "app");
  let created;
  try {
    // Reserve the leaf exclusively. Only a directory created here can be
    // removed by cleanup, even if another installer races this run.
    if (installDir) mkdirSync(path.dirname(target), { recursive: true });
    mkdirSync(target);
    created = lstatSync(target, { bigint: true });
  } catch (error) {
    rmSync(root, { recursive: true, force: true });
    throw new InstalledQaError("INSTALLED_QA_INSTALL_DIR", `cannot reserve a fresh installation directory: ${target} (${error.code})`);
  }
  const owned = () => {
    const info = lstatSync(target, { bigint: true, throwIfNoEntry: false });
    return info?.isDirectory() && info.dev === created.dev && info.ino === created.ino;
  };
  const cleanup = () => {
    try {
      const uninstaller = path.join(target, "uninstall.exe");
      if (owned() && lstatSync(uninstaller, { throwIfNoEntry: false })?.isFile()) spawn(uninstaller, ["/S", `_?=${target}`], { encoding: "utf8", windowsHide: true, shell: false, timeout: RELEASE_CHILD_TIMEOUT_MS.long });
    } catch {  }
    try { if (owned()) rmSync(target, { recursive: true, force: true }); } catch {  }
    try { rmdirSync(root); } catch {  }
  };
  try {
    const result = spawn(installer, ["/S", `/D=${target}`], { encoding: "utf8", windowsHide: true, shell: false, timeout: RELEASE_CHILD_TIMEOUT_MS.long });
    if (result.status !== 0) throw new InstalledQaError("INSTALLED_QA_INSTALL", `sealed installer ${name} failed: ${describe(result)}`);
    if (!owned()) throw new InstalledQaError("INSTALLED_QA_INSTALL_DIR", "the QA installation directory changed during installation");
    const exes = readdirSync(target).filter((entry) => lower(entry).endsWith(".exe") && lower(entry) !== "uninstall.exe" && lstatSync(path.join(target, entry)).isFile());
    const main = pickMainExe(exes, mainExe);
    log({ event: "installed-qa-installed", installer: name, dir: target, executables: exes, main });
    const installedApp = main ? path.join(target, main) : null;
    return { kind: "nsis", installedApp, installedDir: target, binary: installedApp, cleanup };
  } catch (error) { cleanup(); throw error; }
}

/**
 * Opt-in `qa.installed.payloadCopy` (see qa-payload-copy.mjs): the sealed payload is copied into a per-run folder in the per-user
 * installed root and never installed. The runner is bound to the exact candidate executable; `sealed` is hashed from the sealed
 * bytes, independently of the copy that `hashExecutables` hashes before and after the run.
 */
function preparePayloadCopyArtifacts({ sealedDir, name, artifactSha256, payloadCopy, platform, tmpdir, hostPlatform, env, spawn, log, nsis }) {
  const qaRoot = mkdtempSync(path.join(tmpdir, "right-qa-root-"));
  const removeQaRoot = () => { try { rmSync(qaRoot, { recursive: true, force: true }); } catch {  } };
  let copy;
  try {
    copy = preparePayloadCopy({ sealedDir, name, artifactSha256, payloadCopy, platform, hostPlatform, tmpdir, env, spawn, log, host: { hashAppExecutables, mountDmg: prepareMac }, ...(nsis ? { nsis } : {}) });
  } catch (error) { removeQaRoot(); throw error; }
  return {
    kind: copy.kind, artifact: name, artifactSha256, sealed: copy.sealed, hashExecutables: copy.hashExecutables,
    installedApp: copy.installedApp, installedDir: copy.installedDir, binary: copy.binary, qaRoot,
    cleanup: () => { try { copy.cleanup(); } finally { removeQaRoot(); } },
    env: {
      RIGHT_RELEASE_QA_INSTALLED_KIND: copy.kind,
      RIGHT_RELEASE_QA_INSTALLED_ARTIFACT: name,
      RIGHT_RELEASE_QA_INSTALLED_DIR: copy.installedDir,
      RIGHT_RELEASE_QA_INSTALLED_APP: copy.installedApp,
      RIGHTKIT_QA_APP_BINARY: copy.binary,
      RIGHTKIT_QA_UI_BINARY: copy.binary,
      RIGHT_RELEASE_QA_ROOT: qaRoot,
    },
  };
}

export function prepareInstalledArtifacts({ sealedDir, manifest, platform, installDir = null, mainExe = null, payloadCopy = null, deps = {} }) {
  const { spawn = defaultSpawnSync, env = process.env, log = () => {}, hostPlatform = process.platform } = deps;
  const tmpdir = deps.tmpdir ?? realHostPaths({ env, platform: hostPlatform }).tmpdir;
  if (platform === "mac" && hostPlatform !== "darwin") throw new InstalledQaError("INSTALLED_QA_HOST", "mounting the sealed DMG needs macOS");
  if (platform === "win" && hostPlatform !== "win32") throw new InstalledQaError("INSTALLED_QA_HOST", "running the sealed NSIS installer needs Windows");
  const name = selectSealedInstaller({ files: manifest.files, platform });
  const artifactSha256 = (manifest.files ?? []).find((file) => file.name === name)?.sha256 ?? null;
  if (payloadCopy) {
    if (installDir) throw new InstalledQaError("INSTALLED_QA_INSTALL_DIR", "qa.installed.payloadCopy cannot be combined with an install directory");
    return preparePayloadCopyArtifacts({ sealedDir, name, artifactSha256, payloadCopy, platform, tmpdir, hostPlatform, env, spawn, log, nsis: deps.nsis });
  }
  const opened = platform === "win"
    ? prepareWindows({ sealedDir, name, tmpdir, spawn, log, env, installDir, mainExe })
    : prepareMac({ sealedDir, name, tmpdir, spawn, log });
  const hashExecutables = () => hashAppExecutables({ installedApp: opened.installedApp, installedDir: opened.installedDir, platform });
  let sealed, qaRoot;
  try {
    sealed = hashExecutables();
    qaRoot = mkdtempSync(path.join(tmpdir, "right-qa-root-"));
  } catch (error) { opened.cleanup(); throw error; }
  const cleanup = () => { opened.cleanup(); try { rmSync(qaRoot, { recursive: true, force: true }); } catch {  } };
  return {
    kind: opened.kind, artifact: name, artifactSha256, sealed, hashExecutables,
    installedApp: opened.installedApp, installedDir: opened.installedDir, binary: opened.binary, qaRoot, cleanup,
    env: {
      RIGHT_RELEASE_QA_INSTALLED_KIND: opened.kind,
      RIGHT_RELEASE_QA_INSTALLED_ARTIFACT: name,
      RIGHT_RELEASE_QA_INSTALLED_DIR: opened.installedDir,
      ...(opened.installedApp ? { RIGHT_RELEASE_QA_INSTALLED_APP: opened.installedApp, RIGHTKIT_QA_APP_BINARY: opened.installedApp } : {}),
      RIGHT_RELEASE_QA_ROOT: qaRoot,
    },
  };
}
