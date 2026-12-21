#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import { execFile as nodeExecFile, execFileSync as nodeExecFileSync } from "./background-process.mjs";
import { detachWithRetry } from "./hdiutil-detach.mjs";
import { previousPathOf } from "./in-place-install.mjs";
import { assertShippedSwapHelperSigned } from "./swap-helper-bundle.mjs";
import { installAppWindows, InstallAppWindowsError } from "./install-app-windows.mjs";
import { createHash } from "node:crypto";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const LSREGISTER = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
const SIGTERM_WAIT_MS = 15_000;
const POLL_MS = 250;

export class InstallAppError extends Error {
  constructor(code, message) {
    super(message);
    this.code = code;
  }
}

const VALUE_FLAGS = new Set(["--dmg", "--zip", "--app", "--app-name", "--bundle-id", "--dest", "--installer", "--exe", "--payload", "--payload-manifest", "--plugin-dir", "--plugin-app"]);
const BOOL_FLAGS = new Set(["--relaunch", "--no-relaunch", "--json", "--dev", "--recover"]);

export function parseArgs(argv) {
  const opts = { pluginDir: null, pluginApp: null, dmg: null, zip: null, app: null, installer: null, exe: null, payload: [], payloadManifest: null, dev: false, appName: null, bundleId: null, dest: "/Applications", relaunch: null, json: false, recover: false };
  for (let i = 0; i < argv.length; i += 1) {
    const flag = argv[i];
    if (VALUE_FLAGS.has(flag)) {
      const value = argv[i + 1];
      if (value === undefined || value.startsWith("--")) throw new InstallAppError("usage", `${flag} requires a value`);
      i += 1;
      if (flag === "--dmg") opts.dmg = value;
      else if (flag === "--zip") opts.zip = value;
      else if (flag === "--app") opts.app = value;
      else if (flag === "--app-name") opts.appName = value;
      else if (flag === "--bundle-id") opts.bundleId = value;
      else if (flag === "--installer") opts.installer = value;
      else if (flag === "--exe") opts.exe = value;
      else if (flag === "--payload") opts.payload.push(value);
      else if (flag === "--payload-manifest") opts.payloadManifest = value;
      else if (flag === "--plugin-dir") opts.pluginDir = value;
      else if (flag === "--plugin-app") opts.pluginApp = value;
      else opts.dest = value;
    } else if (BOOL_FLAGS.has(flag)) {
      if (flag === "--json") opts.json = true;
      else if (flag === "--dev") opts.dev = true;
      else if (flag === "--recover") opts.recover = true;
      else opts.relaunch = flag === "--relaunch";
    } else {
      throw new InstallAppError("usage", `unknown argument: ${flag}`);
    }
  }
  if (opts.installer !== null) {
    if (opts.dmg !== null || opts.zip !== null || opts.app !== null || opts.recover || opts.dev) throw new InstallAppError("usage", "--installer cannot be combined with --dmg, --zip, --app, --dev or --recover");
    if (!argv.includes("--dest") || opts.exe === null) throw new InstallAppError("usage", "--installer requires --dest <fixed install folder> and --exe <App.exe>");
    if (opts.payloadManifest !== null) opts.payloadManifest = path.resolve(opts.payloadManifest);
    return opts;
  }
  if (opts.payload.length > 0 || opts.payloadManifest !== null) throw new InstallAppError("usage", "--payload and --payload-manifest only apply to --installer (the Windows install)");
  if (argv.includes("--relaunch") && argv.includes("--no-relaunch")) throw new InstallAppError("usage", "--relaunch and --no-relaunch are mutually exclusive");
  const inputs = [opts.dmg, opts.zip, opts.app].filter((v) => v !== null).length;
  if (opts.recover) {
    if (inputs > 0 || opts.dev || opts.relaunch !== null || opts.bundleId !== null) throw new InstallAppError("usage", "--recover only accepts --dest, --app-name, and --json");
    if (opts.appName !== null && (!/^[^/\0]+\.app$/.test(opts.appName) || opts.appName === ".app" || opts.appName.includes(".."))) {
      throw new InstallAppError("usage", "--app-name must be a bare bundle name ending in .app");
    }
    if (!path.isAbsolute(opts.dest)) opts.dest = path.resolve(opts.dest);
    return opts;
  }
  if (inputs === 0) throw new InstallAppError("usage", opts.dev ? "one of --dmg <path.dmg>, --zip <path.zip>, or --app <path.app> is required" : "--dmg <path.dmg> is required");
  if (inputs > 1) throw new InstallAppError("usage", "--dmg, --zip, and --app are mutually exclusive");
  if ((opts.zip !== null || opts.app !== null) && !opts.dev) throw new InstallAppError("usage", "--zip and --app require --dev (only DMGs are installable as release builds)");
  if (opts.dmg !== null && !opts.dmg.toLowerCase().endsWith(".dmg")) throw new InstallAppError("usage", "--dmg must name a .dmg file");
  if (opts.zip !== null && !opts.zip.toLowerCase().endsWith(".zip")) throw new InstallAppError("usage", "--zip must name a .zip file");
  if (opts.app !== null && !opts.app.replace(/\/+$/, "").toLowerCase().endsWith(".app")) throw new InstallAppError("usage", "--app must name a .app bundle");
  if (opts.appName !== null && (!/^[^/\0]+\.app$/.test(opts.appName) || opts.appName === ".app" || opts.appName.includes(".."))) {
    throw new InstallAppError("usage", "--app-name must be a bare bundle name ending in .app");
  }
  if (opts.bundleId !== null && !/^[A-Za-z0-9][A-Za-z0-9.-]*$/.test(opts.bundleId)) throw new InstallAppError("usage", "--bundle-id is not a valid bundle identifier");
  if (!path.isAbsolute(opts.dest)) opts.dest = path.resolve(opts.dest);
  if (opts.dmg !== null) opts.dmg = path.resolve(opts.dmg);
  if (opts.zip !== null) opts.zip = path.resolve(opts.zip);
  if (opts.app !== null) opts.app = path.resolve(opts.app);
  return opts;
}

function xmlUnescape(text) {
  return text.replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&apos;/g, "'").replace(/&amp;/g, "&");
}

export function parsePlist(xml) {
  const cleaned = String(xml).replace(/<\?[\s\S]*?\?>/g, "").replace(/<!--[\s\S]*?-->/g, "").replace(/<!DOCTYPE[^>]*>/gi, "");
  const tokens = [...cleaned.matchAll(/<(\/?)([a-zA-Z]+)(?:\s[^>]*?)?(\s*\/)?>|([^<]+)/g)];
  let pos = 0;
  const skipText = () => { while (pos < tokens.length && tokens[pos][4] !== undefined && tokens[pos][4].trim() === "") pos += 1; };
  function readValue() {
    skipText();
    const t = tokens[pos];
    if (!t || t[4] !== undefined || t[1]) throw new InstallAppError("plist", "malformed plist");
    const name = t[2];
    pos += 1;
    if (t[3]) return name === "true" ? true : name === "false" ? false : "";
    if (name === "dict") {
      const out = {};
      for (;;) {
        skipText();
        const n = tokens[pos];
        if (!n) throw new InstallAppError("plist", "unterminated dict");
        if (n[1] && n[2] === "dict") { pos += 1; return out; }
        if (n[2] !== "key") throw new InstallAppError("plist", "expected key");
        pos += 1;
        const key = tokens[pos]?.[4] !== undefined ? xmlUnescape(tokens[pos++][4]) : "";
        pos += 1;
        out[key] = readValue();
      }
    }
    if (name === "array") {
      const out = [];
      for (;;) {
        skipText();
        const n = tokens[pos];
        if (!n) throw new InstallAppError("plist", "unterminated array");
        if (n[1] && n[2] === "array") { pos += 1; return out; }
        out.push(readValue());
      }
    }
    let text = "";
    if (tokens[pos]?.[4] !== undefined) { text = xmlUnescape(tokens[pos][4]); pos += 1; }
    pos += 1;
    if (name === "integer") return Number(text);
    if (name === "real") return Number(text);
    return text;
  }
  while (pos < tokens.length && !(tokens[pos][2] === "plist" && !tokens[pos][1])) pos += 1;
  if (pos >= tokens.length) throw new InstallAppError("plist", "no <plist> element");
  pos += 1;
  return readValue();
}

export function mountPointsFromAttach(plistXml) {
  const parsed = parsePlist(plistXml);
  const entities = parsed?.["system-entities"];
  if (!Array.isArray(entities)) throw new InstallAppError("attach", "hdiutil attach output has no system-entities");
  return entities.map((e) => e?.["mount-point"]).filter((m) => typeof m === "string" && m.length > 0);
}

export function parseTeamId(codesignDvvOutput) {
  const match = /^TeamIdentifier=(.+)$/m.exec(codesignDvvOutput);
  const value = match?.[1].trim();
  return value && value !== "not set" ? value : null;
}

export function matchPids(psOutput, appBundlePath, { selfPid = process.pid } = {}) {
  const prefix = `${appBundlePath.replace(/\/+$/, "")}/Contents/MacOS/`;
  const pids = [];
  for (const line of String(psOutput).split("\n")) {
    const m = /^\s*(\d+)\s+(.+?)\s*$/.exec(line);
    if (!m) continue;
    const pid = Number(m[1]);
    if (pid === selfPid || pid <= 1) continue;
    if (m[2].startsWith(prefix)) pids.push(pid);
  }
  return pids;
}

export function trashName(appName, now = new Date()) {
  const stamp = now.toISOString().replace(/[:T]/g, "-").replace(/\..*$/, "");
  const base = appName.replace(/\.app$/, "");
  return `${base} ${stamp}.app`;
}

export function launchEnvironment(base = process.env, { home = os.userInfo().homedir } = {}) {
  const environment = { ...base, HOME: home };
  delete environment.CLAUDE_CONFIG_DIR;
  for (const key of Object.keys(environment)) if (/^(RIGHTKIT_(BUILD_|CARGO_|CARRIED_|MANAGED_AGENT_)|RK_GATE_)/.test(key)) delete environment[key];
  return environment;
}

const realExecFile = (cmd, args, options = {}) => new Promise((resolve, reject) => {
  nodeExecFile(cmd, args, { encoding: "utf8", maxBuffer: 64 * 1024 * 1024, windowsHide: true, ...options }, (error, stdout, stderr) => {
    if (error) { error.stdout = stdout; error.stderr = stderr; reject(error); } else resolve({ stdout, stderr });
  });
});

function errText(error) {
  return `${error?.stderr || ""}${error?.stdout || ""}`.trim() || error?.message || String(error);
}

const JOURNAL_RE = /^\.(.+)\.rightkit-install\.json$/;

export function journalPathFor(dest, appName) {
  return path.join(dest, `.${appName.replace(/\.app$/, "")}.rightkit-install.json`);
}

export function writeJournal(fsImpl, file, data) {
  const tmp = `${file}.tmp`;
  const fd = fsImpl.openSync(tmp, "w");
  try { fsImpl.writeSync(fd, `${JSON.stringify(data)}\n`); fsImpl.fsyncSync(fd); }
  finally { fsImpl.closeSync(fd); }
  fsImpl.renameSync(tmp, file);
  try {
    const dfd = fsImpl.openSync(path.dirname(file), "r");
    try { fsImpl.fsyncSync(dfd); } finally { fsImpl.closeSync(dfd); }
  } catch {  }
}

const SWAP_FALLBACK_CODES = new Set(["ENOHELPER", "ENOTSUP", "EINVAL", "ENOSYS"]);
const SWAP_HELPER_NAME = "rightkit-swap";

export function resolveSwapHelper({ env = process.env, fsImpl = fs, pkgDir = path.dirname(fileURLToPath(import.meta.url)) } = {}) {
  const usable = (p) => { try { return fsImpl.statSync(p).isFile(); } catch { return false; } };
  if (env.RIGHTKIT_SWAP && usable(env.RIGHTKIT_SWAP)) return env.RIGHTKIT_SWAP;
  const shipped = path.join(pkgDir, "bin", "darwin", SWAP_HELPER_NAME);
  if (usable(shipped)) return shipped;
  for (const dir of String(env.PATH || "").split(path.delimiter)) {
    if (dir && path.isAbsolute(dir) && usable(path.join(dir, SWAP_HELPER_NAME))) return path.join(dir, SWAP_HELPER_NAME);
  }
  return null;
}

function coded(code, message) {
  const error = new Error(message);
  error.code = code;
  return error;
}

export function runnableHelper(helper, { fsImpl = fs, tmp = os.tmpdir() } = {}) {
  try {
    if (process.platform === "win32" || (fsImpl.statSync(helper).mode & 0o111) !== 0) return helper;
    const bytes = fsImpl.readFileSync(helper);
    const copy = path.join(tmp, `rightkit-swap-${createHash("sha256").update(bytes).digest("hex").slice(0, 16)}`);
    let ready = false;
    try { ready = fsImpl.readFileSync(copy).equals(bytes) && (fsImpl.statSync(copy).mode & 0o111) !== 0; } catch { ready = false; }
    if (!ready) { fsImpl.writeFileSync(copy, bytes, { mode: 0o755 }); fsImpl.chmodSync(copy, 0o755); }
    return copy;
  } catch { return helper; }
}

export function createSwapPaths({ env = process.env, resolve = resolveSwapHelper, execFileSync = nodeExecFileSync, assertSigned = assertShippedSwapHelperSigned } = {}) {
  const checked = new Set();
  return (a, b) => {
    const helper = resolve({ env });
    if (!helper) throw coded("ENOHELPER", `${SWAP_HELPER_NAME} helper not found`);
    if (!checked.has(helper)) { assertSigned({ file: helper, execFileSync }); checked.add(helper); }
    const program = runnableHelper(helper);
    try { execFileSync(program, [a, b], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] }); }
    catch (error) {
      const text = `${error?.stderr || ""}`.trim();
      if (error?.code === "ENOENT" || error?.code === "EACCES") throw coded("ENOHELPER", `${helper} cannot run: ${error.code}`);
      if (error?.status === 3 || /SWAP_UNSUPPORTED/.test(text)) throw coded("ENOTSUP", text || "atomic swap unsupported on this volume");
      throw coded("EIO", text || error?.message || "rightkit-swap failed");
    }
  };
}

function swapBack(swapPaths, fsImpl, a, b) {
  try { swapPaths(a, b); return "atomic"; }
  catch (error) {
    if (!SWAP_FALLBACK_CODES.has(error?.code)) throw error;
    const tmp = `${a}.swapback`;
    fsImpl.renameSync(a, tmp);
    fsImpl.renameSync(b, a);
    fsImpl.renameSync(tmp, b);
    return "two-rename";
  }
}

const defaultIsAlive = (pid) => {
  try { process.kill(pid, 0); return true; } catch (e) { return e.code === "EPERM"; }
};

function retireOldBundle(fsImpl, bundle, installed) {
  const rm = (p) => { if (p) { try { fsImpl.rmSync(p, { recursive: true, force: true }); } catch {  } } };
  rm(bundle);
  rm(previousPathOf(installed));
}

const LOCK_NAME = ".rightkit-install.lock";
const heldLocks = new Set();
function acquireInstallLock({ dest, fsImpl, pid, isAlive }) {
  const lock = path.join(dest, LOCK_NAME);
  for (let attempt = 0; attempt < 2; attempt += 1) {
    try {
      fsImpl.writeFileSync(lock, JSON.stringify({ pid }), { flag: "wx" });
      heldLocks.add(lock);
      return () => { heldLocks.delete(lock); try { fsImpl.rmSync(lock, { force: true }); } catch {  } };
    } catch (error) {
      if (error?.code !== "EEXIST") throw new InstallAppError("lock-failed", `cannot create install lock ${lock}: ${errText(error)}`);
      let holder = null;
      try { holder = JSON.parse(fsImpl.readFileSync(lock, "utf8")).pid; } catch { holder = null; }
      if (Number.isInteger(holder) && isAlive(holder) && !(holder === pid && !heldLocks.has(lock))) throw new InstallAppError("install-locked", `another install holds ${lock} (pid ${holder})`);
      try { fsImpl.rmSync(lock, { force: true }); } catch {  }
    }
  }
  throw new InstallAppError("install-locked", `could not take install lock ${lock}`);
}

export async function recoverInstalls({ dest, appName = null, run, fsImpl, home, now, event, sleep, isAlive = defaultIsAlive, selfPid = process.pid, swapPaths = createSwapPaths() }) {
  let names = [];
  try { names = fsImpl.readdirSync(dest).filter((n) => JOURNAL_RE.test(n)); } catch { return []; }
  if (appName) names = names.filter((n) => n === path.basename(journalPathFor(dest, appName)));
  const results = [];
  for (const name of names.sort()) {
    const file = path.join(dest, name);
    let j;
    try { j = JSON.parse(fsImpl.readFileSync(file, "utf8")); } catch {
      event("recovery-journal-unreadable", { journal: file });
      try { fsImpl.rmSync(file, { force: true }); } catch {  }
      continue;
    }
    if (j.pid && j.pid !== selfPid && isAlive(j.pid)) { event("recovery-skipped", { journal: file, pid: j.pid, reason: "install still running" }); continue; }
    const has = (p) => Boolean(p) && fsImpl.existsSync(p);
    const rm = (p) => { if (p) { try { fsImpl.rmSync(p, { recursive: true, force: true }); } catch {  } } };
    let action;
    let keepJournal = false;
    let keepStaged = false;
    try {
      if (j.swap === "atomic") {
        const swapped = has(j.installed) && Number.isFinite(j.stagedIno) && fsImpl.statSync(j.installed).ino === j.stagedIno;
        if (!has(j.installed)) {
          if (has(j.staged)) { fsImpl.renameSync(j.staged, j.installed); action = "restored-backup"; }
          else action = "cleared";
        } else if (!swapped || !has(j.staged)) action = "cleared";
        else {
          let ok = j.phase === "verified";
          if (!ok) { try { await verifyBundle(run, j.installed, { assess: !j.dev, staple: false }); ok = true; } catch { ok = false; } }
          if (ok) {
            action = "rolled-forward";
          } else {
            swapBack(swapPaths, fsImpl, j.staged, j.installed);
            action = "rolled-back";
          }
        }
      } else if (!has(j.installed)) {
        if (has(j.backup)) { fsImpl.renameSync(j.backup, j.installed); action = "restored-backup"; }
        else action = "cleared";
      } else if (has(j.backup)) {
        let ok = j.phase === "verified";
        if (!ok) { try { await verifyBundle(run, j.installed, { assess: !j.dev, staple: false }); ok = true; } catch { ok = false; } }
        if (ok) {
          rm(j.backup);
          action = "rolled-forward";
        } else {
          rm(j.installed);
          fsImpl.renameSync(j.backup, j.installed);
          action = "rolled-back";
        }
      } else action = "cleared";
    } catch (error) {
      event("recovery-failed", { journal: file, reason: errText(error) });
      continue;
    }
    if (!keepStaged) rm(j.staged);
    if (j.installed) rm(previousPathOf(j.installed));
    if (j.mount && has(j.mount)) {
      const out = await detachWithRetry({ mount: j.mount, log: (e) => event(e.event, e), sleep, detach: (args) => run("/usr/bin/hdiutil", args) });
      if (out.ok) rm(j.mountRoot);
    } else rm(j.mountRoot);
    if (!keepJournal) rm(file);
    event("recovered", { journal: file, action, installed: j.installed });
    results.push({ journal: file, action, installed: j.installed });
  }
  return results;
}

export async function recoverApp(opts, deps = {}) {
  const { execFile = realExecFile, fsImpl = fs, home = os.homedir(), now = () => new Date(), sleep = (ms) => new Promise((r) => setTimeout(r, ms)), emit = () => {}, isAlive, platform = process.platform, env = process.env, swapPaths = createSwapPaths({ env }) } = deps;
  if (platform !== "darwin") throw new InstallAppError("unsupported", `install-app is not implemented on ${platform}`);
  const release = acquireInstallLock({ dest: opts.dest, fsImpl, pid: process.pid, isAlive: isAlive ?? defaultIsAlive });
  let results;
  try { results = await recoverInstalls({ dest: opts.dest, appName: opts.appName, run: (c, a) => execFile(c, a), fsImpl, home, now, event: (name, data = {}) => emit({ event: name, ...data }), sleep, isAlive, swapPaths }); }
  finally { release(); }
  emit({ event: "recover-done", dest: opts.dest, recovered: results.length });
  return { ok: true, recovered: results };
}

export async function installApp(opts, deps = {}) {
  const {
    execFile = realExecFile,
    platform = process.platform,
    fsImpl = fs,
    home = os.homedir(),
    now = () => new Date(),
    sleep = (ms) => new Promise((r) => setTimeout(r, ms)),
    kill = (pid, sig) => process.kill(pid, sig),
    emit = () => {},
    tmpdir = os.tmpdir(),
    pid = process.pid,
    isAlive = defaultIsAlive,
    signalTarget = process,
    exit = (code) => process.exit(code),
    env = process.env,
    swapPaths = createSwapPaths({ env }),
  } = deps;
  const dev = opts.dev === true;
  const event = (name, data = {}) => emit({ event: name, ...(dev ? { dev: true } : {}), ...data });
  const run = (cmd, args) => execFile(cmd, args);
  let mountRoot = null;
  let extractRoot = null;
  let mounted = false;
  let mountPoint = null;
  let failedStage = "start";
  let swap = null;
  let releaseLock = () => {};
  let devOldRemoved = false;

  const removeQuiet = (p) => { if (p) { try { fsImpl.rmSync(p, { recursive: true, force: true }); } catch {  } } };
  const rollbackSwap = () => {
    if (!swap) return;
    const s = swap;
    swap = null;
    try {
      if (s.mode === "atomic") {
        if (!s.final) {
          if (s.swapped) swapBack(swapPaths, fsImpl, s.staged, s.installed);
          removeQuiet(s.staged);
          removeQuiet(s.journal);
        }
      } else if (!s.final) {
        if (s.stagedIn) removeQuiet(s.installed);
        if (s.backedUp && !fsImpl.existsSync(s.installed)) fsImpl.renameSync(s.backup, s.installed);
        removeQuiet(s.staged);
        removeQuiet(s.journal);
      } else {
        removeQuiet(s.staged);
      }
    } catch {  }
  };
  let signaled = false;
  const onSignal = (sig) => {
    if (signaled) return;
    signaled = true;
    (async () => {
      try {
        rollbackSwap();
        event("interrupted", { signal: sig });
        await detach();
        cleanupExtract();
      } catch {  }
      releaseLock();
      exit(128 + (os.constants.signals[sig] || 0));
    })();
  };
  const handlers = { SIGINT: () => onSignal("SIGINT"), SIGTERM: () => onSignal("SIGTERM") };

  const detach = async () => {
    if (!mounted) return;
    mounted = false;
    await detachWithRetry({ mount: mountPoint, log: (e) => event(e.event, e), sleep, detach: (args) => run("/usr/bin/hdiutil", args) });
    try { fsImpl.rmSync(mountRoot, { recursive: true, force: true }); } catch {  }
  };
  const cleanupExtract = () => {
    if (!extractRoot) return;
    try { fsImpl.rmSync(extractRoot, { recursive: true, force: true }); } catch {  }
    extractRoot = null;
  };

  try {
    if (platform !== "darwin") throw new InstallAppError("unsupported", `install-app is not implemented on ${platform}`);
    for (const [sig, fn] of Object.entries(handlers)) signalTarget.on(sig, fn);
    const inputPath = opts.dmg ?? opts.zip ?? opts.app;
    const inputKind = opts.dmg ? "dmg" : opts.zip ? "zip" : "app";
    event("start", { [inputKind]: inputPath, dest: opts.dest });
    if (dev) event("dev-build", { note: "DEV BUILD (not notarized)" });
    if (!fsImpl.existsSync(inputPath)) throw new InstallAppError(`${inputKind}-missing`, `${inputKind.toUpperCase()} not found: ${inputPath}`);
    if (!fsImpl.existsSync(opts.dest)) throw new InstallAppError("dest-missing", `destination not found: ${opts.dest}`);

    releaseLock = acquireInstallLock({ dest: opts.dest, fsImpl, pid, isAlive });
    await recoverInstalls({ dest: opts.dest, appName: opts.appName, run, fsImpl, home, now, event, sleep, isAlive, selfPid: pid, swapPaths });

    let sourceApp = null;
    const pickApp = (dir, label) => {
      const apps = fsImpl.readdirSync(dir).filter((n) => n.endsWith(".app"));
      if (opts.appName) return apps.includes(opts.appName) ? path.join(dir, opts.appName) : null;
      if (apps.length === 1) return path.join(dir, apps[0]);
      if (apps.length > 1) throw new InstallAppError("ambiguous-app", `${label} contains multiple apps (${apps.join(", ")}); pass --app-name`);
      return null;
    };
    if (opts.dmg) {
      failedStage = "attach";
      mountRoot = fsImpl.mkdtempSync(path.join(tmpdir, "right-install-app-"));
      const attached = await run("/usr/bin/hdiutil", ["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountrandom", mountRoot, "-plist", opts.dmg]);
      const mounts = mountPointsFromAttach(attached.stdout);
      if (mounts.length === 0) throw new InstallAppError("attach", "DMG attached but exposed no mount point");
      mountPoint = mounts[0];
      mounted = true;
      for (const mp of mounts) {
        sourceApp = pickApp(mp, "DMG");
        if (sourceApp) break;
      }
      if (!sourceApp) throw new InstallAppError("app-not-found", opts.appName ? `${opts.appName} not found in DMG` : "no .app found in DMG");
    } else if (opts.zip) {
      failedStage = "extract";
      extractRoot = fsImpl.mkdtempSync(path.join(tmpdir, "right-install-app-zip-"));
      try { await run("/usr/bin/ditto", ["-x", "-k", opts.zip, extractRoot]); }
      catch (error) { throw new InstallAppError("zip-extract", `ditto -x -k failed for ${opts.zip}: ${errText(error)}`); }
      sourceApp = pickApp(extractRoot, "zip");
      if (!sourceApp) throw new InstallAppError("app-not-found", opts.appName ? `${opts.appName} not found in zip` : "no .app found in zip");
    } else {
      sourceApp = opts.app.replace(/\/+$/, "");
      if (opts.appName && path.basename(sourceApp) !== opts.appName) throw new InstallAppError("app-not-found", `--app is ${path.basename(sourceApp)}, not ${opts.appName}`);
    }
    const appName = path.basename(sourceApp);
    const installed = path.join(opts.dest, appName);
    const hadInstalled = fsImpl.existsSync(installed);

    failedStage = "verify";
    const { team: newTeam, ticket } = await verifyBundle(run, sourceApp, { assess: !dev, staple: !dev, dmg: opts.dmg });
    const newBundleId = await readBundleId(run, sourceApp);
    if (opts.bundleId && newBundleId !== opts.bundleId) throw new InstallAppError("bundle-id-mismatch", `${inputKind.toUpperCase()} app bundle id ${newBundleId} != --bundle-id ${opts.bundleId}`);
    let installedTeam = null;
    if (hadInstalled) {
      const installedBundleId = await readBundleId(run, installed);
      if (installedBundleId !== newBundleId) throw new InstallAppError("bundle-id-mismatch", `${inputKind.toUpperCase()} app bundle id ${newBundleId} != installed bundle id ${installedBundleId}`);
      try { installedTeam = await teamIdOf(run, installed); } catch { installedTeam = null; }
      if (installedTeam && installedTeam !== newTeam) throw new InstallAppError("team-id-changed", `refusing team change: installed ${installedTeam}, ${inputKind.toUpperCase()} ${newTeam}`);
    }
    const bundleId = opts.bundleId || newBundleId;
    event("verified", { app: appName, bundleId, teamId: newTeam, replacing: hadInstalled, ...(ticket ? { ticket } : {}) });

    failedStage = "stage";
    const base = appName.replace(/\.app$/, "");
    const staged = path.join(opts.dest, `.${base}.rightkit-install.app`);
    const backup = hadInstalled && !dev ? previousPathOf(installed) : null;
    const journal = journalPathFor(opts.dest, appName);
    const journalData = { schema: 1, appName, pid, phase: "staging", dev, installed, backup, staged, mount: mountPoint, mountRoot };
    removeQuiet(staged);
    writeJournal(fsImpl, journal, journalData);
    swap = { installed, backup, staged, journal, mode: null, swapped: false, backedUp: false, stagedIn: false, final: false };
    try { await run("/usr/bin/ditto", [sourceApp, staged]); }
    catch (error) {
      rollbackSwap();
      throw new InstallAppError("ditto-failed", `ditto failed (${errText(error)}); previous app untouched`);
    }
    {
      const { team: stagedTeam } = await verifyBundle(run, staged, { assess: !dev, staple: false });
      const stagedId = await readBundleId(run, staged);
      if (stagedTeam !== newTeam || stagedId !== newBundleId) throw new InstallAppError("staged-mismatch", `staged copy ${staged} does not match the verified source (team ${stagedTeam}, bundle id ${stagedId})`);
    }

    failedStage = "quit";
    const wasRunning = hadInstalled ? (await findPids(run, installed)).length > 0 : false;
    const quit = hadInstalled ? await quitApp(run, kill, sleep, installed) : { pids: [], killed: [] };
    event("quit", { wasRunning, pids: quit.pids, forced: quit.killed });

    failedStage = "replace";
    let jd = journalData;
    let swapMode;
    if (!hadInstalled) {
      swapMode = "rename";
      swap.mode = "two-rename";
      writeJournal(fsImpl, journal, { ...jd, phase: "swapping", swap: swapMode });
      fsImpl.renameSync(staged, installed);
      swap.stagedIn = true;
    } else if (dev) {
      swapMode = "replace";
      swap.mode = "two-rename";
      jd = { ...journalData, swap: "two-rename", backup: null };
      writeJournal(fsImpl, journal, { ...jd, phase: "swapping" });
      devOldRemoved = true;
      fsImpl.rmSync(installed, { recursive: true, force: true });
      fsImpl.renameSync(staged, installed);
      swap.stagedIn = true;
    } else {
      jd = { ...journalData, swap: "atomic", backup: null, stagedIno: fsImpl.statSync(staged).ino };
      writeJournal(fsImpl, journal, { ...jd, phase: "swapping" });
      swap.mode = "atomic";
      try { swapPaths(staged, installed); swap.swapped = true; swapMode = "atomic"; }
      catch (error) {
        if (!SWAP_FALLBACK_CODES.has(error?.code)) throw new InstallAppError("swap-failed", `atomic swap failed (${errText(error)}); previous app untouched`);
        event("swap-fallback", { reason: error.code, detail: errText(error) });
        swapMode = "two-rename";
        swap.mode = "two-rename";
        jd = { ...journalData, swap: "two-rename" };
        writeJournal(fsImpl, journal, { ...jd, phase: "swapping" });
        removeQuiet(backup);
        fsImpl.renameSync(installed, backup); swap.backedUp = true;
        fsImpl.renameSync(staged, installed);
        swap.stagedIn = true;
      }
      if (swapMode === "atomic") writeJournal(fsImpl, journal, { ...jd, phase: "swapped" });
    }
    if (dev) {
      try { await run("/usr/bin/xattr", ["-dr", "com.apple.quarantine", installed]); }
      catch (error) { event("quarantine-clear-failed", { installed, reason: errText(error) }); }
    }
    await detach();
    cleanupExtract();

    failedStage = "reverify";
    await verifyBundle(run, installed, { assess: !dev, staple: false });
    writeJournal(fsImpl, journal, { ...jd, phase: "verified", mount: null, mountRoot: null });
    swap.final = true;

    const oldBundle = swapMode === "atomic" ? staged : backup;
    if (hadInstalled && oldBundle) retireOldBundle(fsImpl, oldBundle, installed);
    else removeQuiet(previousPathOf(installed));
    removeQuiet(journal);
    swap = null;
    event("replaced", { installed, previous: null, swap: swapMode });

    if (opts.app && path.resolve(sourceApp) !== path.resolve(installed)) {
      try { await run(LSREGISTER, ["-u", sourceApp]); event("unregistered", { path: sourceApp }); }
      catch (error) { event("unregister-failed", { path: sourceApp, reason: errText(error) }); }
    }

    const relaunch = opts.relaunch === null ? wasRunning : opts.relaunch;
    if (relaunch) {
      failedStage = "relaunch";
      const launchEnv = launchEnvironment(env);
      await execFile("/usr/bin/open", ["-g", "-j", "--env", `HOME=${launchEnv.HOME}`, installed], { env: launchEnv });
      event("relaunched", { bundleId, installed });
    }
    const result = { ok: true, app: appName, installed, bundleId, teamId: newTeam, previous: null, swap: swapMode, relaunched: relaunch, ...(dev ? { dev: true } : {}) };
    event("done", result);
    return result;
  } catch (error) {
    rollbackSwap();
    let reason = error instanceof InstallAppError ? error.message : errText(error);
    if (dev && devOldRemoved) {
      reason = `${reason}; the dev install keeps no old copy, so the failed install was removed: reinstall from an older DMG`;
      if (error instanceof InstallAppError) error.message = reason;
    }
    event("failed", { stage: failedStage, code: error.code || "error", reason });
    if (!(error instanceof InstallAppError)) throw new InstallAppError("error", reason);
    throw error;
  } finally {
    for (const [sig, fn] of Object.entries(handlers)) signalTarget.off(sig, fn);
    rollbackSwap();
    await detach();
    cleanupExtract();
    releaseLock();
  }
}

async function verifyBundle(run, app, { assess, staple, dmg = null }) {
  const step = async (code, cmd, args) => {
    try { return await run(cmd, args); }
    catch (error) { throw new InstallAppError(code, `${code} failed for ${app}: ${errText(error)}`); }
  };
  await step("codesign-verify", "/usr/bin/codesign", ["--verify", "--deep", "--strict", app]);
  const team = await teamIdOf(run, app);
  if (!team) throw new InstallAppError("team-id-missing", `${app} has no Team ID (ad-hoc or unsigned)`);
  await step("codesign-requirement", "/usr/bin/codesign", ["-dr", "-", app]);
  if (assess) await step("spctl-assess", "/usr/sbin/spctl", ["--assess", "--type", "execute", app]);
  let ticket = null;
  let haveStapler = true;
  if (staple) {
    try { await run("/usr/bin/xcrun", ["--find", "stapler"]); } catch { haveStapler = false; }
  }
  if (staple && !haveStapler) {
    if (dmg) await step("spctl-dmg", "/usr/sbin/spctl", ["-a", "-t", "open", "--context", "context:primary-signature", dmg]);
    const assessed = await step("spctl-notarized", "/usr/sbin/spctl", ["-a", "-t", "exec", "-vv", app]);
    if (!/Notarized Developer ID/.test(`${assessed?.stderr || ""}\n${assessed?.stdout || ""}`)) {
      throw new InstallAppError("spctl-notarized", `spctl-notarized failed for ${app}: not accepted as Notarized Developer ID`);
    }
    ticket = "spctl-only";
  } else if (staple) {
    try { await run("/usr/bin/xcrun", ["stapler", "validate", app]); ticket = "app-ticket"; }
    catch (error) {
      if (!dmg) throw new InstallAppError("stapler-validate", `stapler-validate failed for ${app}: ${errText(error)}`);
      await step("stapler-validate", "/usr/bin/xcrun", ["stapler", "validate", dmg]);
      await step("spctl-dmg", "/usr/sbin/spctl", ["-a", "-t", "open", "--context", "context:primary-signature", dmg]);
      const assessed = await step("spctl-notarized", "/usr/sbin/spctl", ["-a", "-t", "exec", "-vv", app]);
      if (!/Notarized Developer ID/.test(`${assessed?.stderr || ""}\n${assessed?.stdout || ""}`)) {
        throw new InstallAppError("spctl-notarized", `spctl-notarized failed for ${app}: not accepted as Notarized Developer ID`);
      }
      ticket = "dmg-ticket";
    }
  }
  return { team, ticket };
}

async function teamIdOf(run, app) {
  const out = await run("/usr/bin/codesign", ["-dvv", app]);
  return parseTeamId(`${out.stderr || ""}\n${out.stdout || ""}`);
}

async function readBundleId(run, app) {
  let out;
  try { out = await run("/usr/bin/plutil", ["-convert", "json", "-o", "-", path.join(app, "Contents", "Info.plist")]); }
  catch (error) { throw new InstallAppError("info-plist", `cannot read Info.plist of ${app}: ${errText(error)}`); }
  const id = JSON.parse(out.stdout)?.CFBundleIdentifier;
  if (typeof id !== "string" || !id) throw new InstallAppError("info-plist", `no CFBundleIdentifier in ${app}`);
  return id;
}

async function findPids(run, app) {
  const ps = await run("/bin/ps", ["-axo", "pid=,comm="]);
  return matchPids(ps.stdout, app);
}

async function quitApp(run, kill, sleep, app) {
  const pids = await findPids(run, app);
  const send = (pid, sig) => { try { kill(pid, sig); } catch (e) { if (e.code !== "ESRCH") throw e; } };
  for (const pid of pids) send(pid, "SIGTERM");
  let waited = 0;
  let remaining = pids.length ? await findPids(run, app) : [];
  while (remaining.length && waited < SIGTERM_WAIT_MS) {
    await sleep(POLL_MS);
    waited += POLL_MS;
    remaining = await findPids(run, app);
  }
  for (const pid of remaining) send(pid, "SIGKILL");
  if (remaining.length) await sleep(POLL_MS);
  return { pids, killed: remaining };
}

async function installAppPlugin(opts, emit, deps = {}) {
  const { registerAppPlugin, readPluginManifest } = await import("./plugin-delivery.mjs");
  const pluginDir = path.resolve(opts.pluginDir);
  const manifest = readPluginManifest(pluginDir);
  const result = registerAppPlugin({ app: opts.pluginApp ?? manifest.name, pluginDir, version: manifest.version, ...(deps.pluginDeps ?? {}), log: () => {} });
  emit({ event: "plugin-registered", plugin: result.plugin, version: result.version, roots: result.roots.map((item) => item.root) });
}

export async function main(argv = process.argv.slice(2), io = {}) {
  const stdout = io.stdout || ((s) => console.log(s));
  const stderr = io.stderr || ((s) => console.error(s));
  let opts;
  try { opts = parseArgs(argv); }
  catch (error) {
    stderr(`right-release install-app: ${error.message}`);
    stderr("usage: right-release install-app (--dmg <path.dmg> | --dev (--zip <path.zip> | --app <path.app> | --dmg <path.dmg>)) [--app-name Pulse.app] [--bundle-id dev.orthic.pulse] [--dest /Applications] [--relaunch|--no-relaunch] [--json]");
    stderr("       right-release install-app --recover [--dest /Applications] [--app-name Pulse.app] [--json]");
    stderr("       right-release install-app --installer <Setup.exe> --dest <fixed install folder> --exe <App.exe> [--payload <file>]... [--payload-manifest <json>] [--json]   (Windows: in place; payload-only rollback, never the whole folder)");
    stderr("  --dev installs a Developer ID-signed, NOT notarized build (skips spctl/stapler, clears quarantine on the new bundle).");
    return 2;
  }
  const emit = (e) => {
    if (opts.json) { stdout(JSON.stringify({ schema: 1, ts: new Date().toISOString(), ...e })); return; }
    const { event, ...rest } = e;
    if (event === "failed") stderr(`install-app: failed at ${rest.stage}: ${rest.reason}`);
    else if (event === "dev-build") stdout(`install-app: ${rest.note}`);
    else stdout(`install-app: ${event}${Object.keys(rest).length ? ` ${JSON.stringify(rest)}` : ""}`);
  };
  try {
    if (opts.installer !== null) {
      installAppWindows(opts, { ...io.deps, event: (name, data = {}) => emit({ event: name, ...data }) });
      emit({ event: "done", dest: opts.dest });
      return 0;
    }
    if (opts.recover) await recoverApp(opts, { ...io.deps, emit });
    else await installApp(opts, { ...io.deps, emit });
    if (opts.pluginDir && !opts.recover) await installAppPlugin(opts, emit, io.deps);
    return 0;
  } catch (error) {
    if (error?.code === "RK_PLUGIN_DELIVERY") { stderr(`install-app: the app is installed but its plugin is not current: ${error.message}`); return 1; }
    if (error instanceof InstallAppWindowsError) { stderr(`install-app: ${error.code}: ${error.message}`); return error.code === "unsupported" ? 3 : 1; }
    return error.code === "unsupported" ? 3 : 1;
  }
}

if (invokedDirectly(import.meta.url)) {
  main().then((code) => { process.exitCode = code; });
}
