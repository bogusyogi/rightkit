import * as fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";

import { requestSigningAgentSync, validateNotaryAgentReport } from "./signing-agent-client.mjs";
import { installSigningAgent, requireMacGuiSession } from "./signing-agent-install.mjs";
import { signingAgentPaths, defaultSigningRoots, ensurePrivateDirectory, privatePath, within, NOTARIZATION_TIMEOUT_MS, MAX_NOTARIZATION_TIMEOUT_MS, AGENT_IDENTIFIER_PATTERN, CODESIGN_IDENTIFIER_SCHEMA } from "./rightkit-signing-agent.mjs";
import { refuseManagedEnvSecrets } from "./managed-host-secrets.mjs";
import { RELEASE_CHILD_TIMEOUT_MS } from "./release-child.mjs";

// One codesign call's time limit: the same quick limit as the release's other short steps; a call past it is stopped and reported.
export const CODESIGN_LIMIT_MS = RELEASE_CHILD_TIMEOUT_MS.quick;
export const CODESIGN_TIMEOUT_EXIT = 124;

export class MacSigningSessionError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "MacSigningSessionError";
    this.code = code;
  }
}

const capture = { encoding: "utf8", stdio: "pipe", timeout: 5000, shell: false };
const interactionDenied = (r) => r.status === 36 || /errSecInteractionNotAllowed|User interaction is not allowed/i.test(`${r.stderr ?? ""}`);

export function detectMacSigningSession({ env = process.env, run = spawnSync } = {}) {
  if (env.SSH_CONNECTION || env.SSH_TTY || env.SSH_CLIENT) return { guiRunner: true, reason: "SSH security session" };
  const manager = run("/bin/launchctl", ["managername"], capture);
  if (manager.error || manager.status !== 0 || !String(manager.stdout ?? "").trim()) {
    throw new MacSigningSessionError("MAC_SIGNING_SESSION_UNKNOWN", "Cannot determine launchctl security session before macOS signing");
  }
  const name = String(manager.stdout).trim();
  if (name !== "Aqua") return { guiRunner: true, reason: `launchctl manager ${name}` };
  const probe = run("/usr/bin/security", ["show-keychain-info", path.join(os.userInfo().homedir, "Library/Keychains/login.keychain-db")], capture);
  if (interactionDenied(probe)) return { guiRunner: true, reason: "login keychain interaction denied (exit 36)" };
  if (probe.error || probe.status !== 0) throw new MacSigningSessionError("MAC_SIGNING_KEYCHAIN_PROBE_FAILED", `Login keychain metadata probe failed (exit ${probe.status ?? "unavailable"})`);
  return { guiRunner: false, reason: "Aqua security session" };
}

export function codesignAgentItems(commands) {
  if (!Array.isArray(commands) || !commands.length) throw new TypeError("Codesign commands required");
  return commands.map((args) => {
    if (!Array.isArray(args) || args.some((arg) => typeof arg !== "string")) throw new TypeError("Invalid codesign command");
    const item = {};
    for (let i = 0; i < args.length - 1; i++) {
      const option = args[i];
      if (option === "--force" && item.force === undefined) item.force = true;
      else if (option === "--timestamp" && item.timestamp === undefined) item.timestamp = true;
      else if (option === "--options" && args[i + 1] === "runtime" && item.runtime === undefined) { item.runtime = true; i++; }
      else if (option === "--sign" && item.identity === undefined) item.identity = args[++i];
      else if (option === "--identifier" && item.identifier === undefined) item.identifier = args[++i];
      else if (option === "--entitlements" && item.entitlements === undefined) item.entitlements = args[++i];
      else if (option === "--preserve-metadata=entitlements" && item.preserveEntitlements === undefined) item.preserveEntitlements = true;
      else throw new TypeError(`Unsupported agent codesign option: ${option}`);
    }
    item.path = args.at(-1);
    if (item.identifier !== undefined && !AGENT_IDENTIFIER_PATTERN.test(item.identifier)) throw new TypeError("Agent signing requires a reverse-DNS codesign identifier");
    if (!item.identity || item.identity === "-" || !path.isAbsolute(item.path ?? "")
      || (item.entitlements !== undefined && !path.isAbsolute(item.entitlements))) throw new TypeError("Agent signing requires real identity & absolute paths");
    return item;
  });
}
// The agent's node is its own macOS program: a volume it holds no privacy grant for (an external disk) refuses it
// with "Operation not permitted", and a grant lapses whenever node is updated. Code off the home disk is therefore
// copied into the agent's private request folder, signed there and moved back by this process, which can reach it.
const copyTimeout = { encoding: "utf8", stdio: "pipe", timeout: 600000, shell: false };
function ditto(run, from, to) {
  const r = run("/usr/bin/ditto", [from, to], copyTimeout);
  if (r.error || r.status !== 0) throw new MacSigningSessionError("MAC_SIGNING_AGENT_STAGING", `Copy ${from} -> ${to} failed (exit ${r.status ?? "none"}): ${String(r.stderr ?? r.error?.message ?? "").trim()}`);
}
function offHomeDisk(io, home, file) {
  try { return io.statSync(file).dev !== io.statSync(home).dev; } catch { return false; }
}
// codesign signs a bundle's main executable as part of its bundle (Info.plist bound, resources sealed), so that
// executable is copied with the bundle around it; any other file is copied alone.
const BUNDLE = /\.(app|appex|xpc|framework|bundle|plugin|systemextension)$/i;
export function bundleOwning(file) {
  const parent = path.dirname(file);
  if (path.basename(parent) === "MacOS" && path.basename(path.dirname(parent)) === "Contents" && BUNDLE.test(path.dirname(path.dirname(parent)))) return path.dirname(path.dirname(parent));
  const framework = path.dirname(path.dirname(parent));
  if (path.basename(path.dirname(parent)) === "Versions" && /\.framework$/i.test(framework) && path.basename(framework, path.extname(framework)) === path.basename(file)) return framework;
  return file;
}

// The copies live in a private temp folder on the home disk that the installed signing roots already cover;
// the agent's own request folder holds entitlements only and refuses code.
function agentCopies({ io, run, home, roots }) {
  const copies = [];
  let folder;
  const directory = () => {
    if (folder) return folder;
    // $TMPDIR may itself be on the other disk (a gate step points it there), so the folder is the first
    // signing root on the home disk, trying $TMPDIR first.
    const temp = [os.tmpdir(), ...roots].map((dir) => { try { return io.realpathSync(dir); } catch { return null; } })
      .find((dir) => dir && !offHomeDisk(io, home, dir) && roots.some((root) => within(root, dir) || within(io.realpathSync(root), dir)));
    if (!temp) throw new MacSigningSessionError("MAC_SIGNING_AGENT_STAGING", `Code on another disk needs a signing root on the home disk; none of ${roots.join(", ")} is one`);
    folder = io.mkdtempSync(path.join(temp, "rk-sign-"));
    io.chmodSync(folder, 0o700);
    return folder;
  };
  return {
    copies,
    cleanup() { if (folder) io.rmSync(folder, { recursive: true, force: true }); },
    stage(source) {
      if (!offHomeDisk(io, home, source)) return source;
      const unit = bundleOwning(source);
      const target = path.join(directory(), `copy-${copies.length}`, path.basename(unit));
      ditto(run, unit, target);
      copies.push({ source: unit, target });
      return path.join(target, path.relative(unit, source));
    },
    // The updater signer is itself a program: run from a project on another disk, neither it nor pnpm can be read by the
    // agent. This folder holds the project's own Tauri CLI and nothing else, so `pnpm exec tauri` finds it there.
    signerFolder(cwd) {
      if (!offHomeDisk(io, home, cwd)) return cwd;
      let cli;
      for (let dir = path.resolve(cwd); !cli; dir = path.dirname(dir)) {
        const candidate = path.join(dir, "node_modules/@tauri-apps/cli");
        if (io.existsSync(candidate)) cli = io.realpathSync(candidate);
        else if (dir === path.dirname(dir)) throw new MacSigningSessionError("MAC_SIGNING_AGENT_STAGING", `Updater signing needs @tauri-apps/cli installed in ${cwd}`);
      }
      const native = io.readdirSync(path.dirname(cli)).filter((name) => name.startsWith("cli-darwin-"));
      if (!native.length) throw new MacSigningSessionError("MAC_SIGNING_AGENT_STAGING", `Updater signing found no macOS binary of @tauri-apps/cli beside ${cli}`);
      const signer = path.join(directory(), "signer");
      const packages = path.join(signer, "node_modules/@tauri-apps");
      io.mkdirSync(path.join(signer, "node_modules/.bin"), { recursive: true });
      io.mkdirSync(packages, { recursive: true });
      ditto(run, cli, path.join(packages, "cli"));
      for (const name of native) ditto(run, io.realpathSync(path.join(path.dirname(cli), name)), path.join(packages, name));
      io.symlinkSync("../@tauri-apps/cli/tauri.js", path.join(signer, "node_modules/.bin/tauri"));
      io.writeFileSync(path.join(signer, "package.json"), JSON.stringify({ private: true }));
      return signer;
    },
    // Swap the signed copy in beside the original, so a failed copy never leaves a half-written file in place.
    putBack(from, to) {
      const temp = `${to}.rk-signed-${process.pid}`;
      io.rmSync(temp, { recursive: true, force: true });
      ditto(run, from, temp);
      if (!io.existsSync(to) || !io.statSync(to).isDirectory()) { io.renameSync(temp, to); return; }
      const old = `${to}.rk-unsigned-${process.pid}`;
      io.renameSync(to, old);
      try { io.renameSync(temp, to); }
      catch (error) {
        io.renameSync(old, to);
        io.rmSync(temp, { recursive: true, force: true });
        throw new MacSigningSessionError("MAC_SIGNING_AGENT_STAGING", `Could not put the signed copy back at ${to}: ${error.message}`);
      }
      io.rmSync(old, { recursive: true, force: true });
    },
    unstage(text) { return copies.reduce((out, { source, target }) => out.split(target).join(source), String(text)); },
  };
}

// Inside-out signing needs each nested item back in place before its bundle is signed, so staged items go one per request.
export function runMacGuiSigning(options = {}) {
  const { kind, commands, io = fs, home = os.userInfo().homedir } = options;
  if (kind === "codesign" && Array.isArray(commands) && commands.length > 1
    && commands.some((args) => Array.isArray(args) && typeof args.at(-1) === "string" && offHomeDisk(io, home, args.at(-1)))) {
    return commands.flatMap((args) => runMacGuiSigningRequest({ ...options, commands: [args] }));
  }
  return runMacGuiSigningRequest(options);
}

function runMacGuiSigningRequest({ kind, commands, files, cwd = process.cwd(), env = process.env,
  run = spawnSync, io = fs, timeoutMs = 180000, home = os.userInfo().homedir,
  uid = process.getuid?.(), username = os.userInfo().username, allowedRoots,
  request = requestSigningAgentSync, install = installSigningAgent } = {}) {
  if (!Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > 180000) throw new TypeError("Signing timeout must be 1..180000ms");
  if (!["codesign", "updater"].includes(kind)) throw new TypeError("Only typed codesign & updater requests supported");
  const paths = signingAgentPaths(home);
  let roots = allowedRoots ?? defaultSigningRoots(home, env.RIGHTKIT_MANAGED_ROOT, [], env);
  if (!allowedRoots && io.existsSync(paths.config)) {
    privatePath(paths.config, 0o600, { io, uid });
    roots = JSON.parse(io.readFileSync(paths.config, "utf8")).roots;
  }
  roots = roots.filter((root) => io.existsSync(root));
  const plan = { schema: 1, type: kind, allowedRoots: roots, cwd: path.resolve(cwd), timeoutMs };
  let staging;
  const stagingDirectory = () => {
    if (!staging) {
      ensurePrivateDirectory(paths.directory, { io, uid });
      ensurePrivateDirectory(path.join(paths.directory, "requests"), { io, uid });
      staging = io.mkdtempSync(path.join(paths.directory, "requests/request-"));
      io.chmodSync(staging, 0o700);
      plan.allowedRoots = [...roots, staging];
    }
    return staging;
  };
  const copies = agentCopies({ io, run, home, roots });
  try {
    if (kind === "codesign") {
      plan.items = codesignAgentItems(commands);
      if (plan.items.some((item) => item.identifier !== undefined)) plan.schema = CODESIGN_IDENTIFIER_SCHEMA;
      for (const item of plan.items) {
        if (!item.entitlements || (!offHomeDisk(io, home, item.entitlements)
          && roots.some((root) => within(root, item.entitlements) && within(io.realpathSync(root), io.realpathSync(item.entitlements))))) continue;
        const target = path.join(stagingDirectory(), `${plan.items.indexOf(item)}.plist`);
        io.writeFileSync(target, io.readFileSync(item.entitlements), { mode: 0o600, flag: "wx" });
        item.entitlements = target;
      }
      for (const item of plan.items) item.path = copies.stage(item.path);
    } else {
      if (!Array.isArray(files) || !files.length || files.some((file) => typeof file !== "string" || !path.isAbsolute(file))) throw new TypeError("Updater artifacts must be absolute paths");
      plan.files = files.map((file) => copies.stage(file));
      plan.cwd = copies.signerFolder(plan.cwd);
    }
    const clientOptions = { home, timeoutMs: timeoutMs + 5000 };
    let report;
    try { report = request(plan, clientOptions); }
    catch (error) {
      let missing = error.code === "MAC_SIGNING_AGENT_UNAVAILABLE";
      if (!missing && plan.schema === CODESIGN_IDENTIFIER_SCHEMA && error.code === "MAC_SIGNING_AGENT_PROTOCOL") {
        const health = request({ schema: 1, type: "health" }, { home, timeoutMs: 1500 });
        missing = !health.capabilities?.includes("codesign-identifier");
      }
      if (!missing) { if (copies.copies.length) error.message = copies.unstage(error.message); throw error; }
      requireMacGuiSession({ run, uid });
      install({ home, username, uid, run, io, managedRoot: env.RIGHTKIT_MANAGED_ROOT });
      report = request(plan, clientOptions);
    }
    if (report.schema !== 1 || report.ok !== true || !Array.isArray(report.results)
      || report.results.length !== (plan.items?.length ?? plan.files.length)
      || report.results.some((r) => r.status !== 0 || typeof r.stdout !== "string" || typeof r.stderr !== "string")
      || (kind === "updater" && report.results.some((r) => r.stdout || r.stderr))) {
      throw new MacSigningSessionError("MAC_SIGNING_AGENT_PROTOCOL", "Signing agent returned invalid results");
    }
    for (const { source, target } of copies.copies) {
      if (kind === "codesign") copies.putBack(target, source);
      else copies.putBack(`${target}.sig`, `${source}.sig`);
    }
    return report.results.map((r) => ({ ...r, stdout: copies.unstage(r.stdout), stderr: copies.unstage(r.stderr) }));
  } finally { if (staging) io.rmSync(staging, { recursive: true, force: true }); copies.cleanup(); }
}

export function runMacCodesignCommands(commands, options = {}) {
  const { cwd = process.cwd(), env = process.env, run = spawnSync } = options;
  const session = detectMacSigningSession({ env, run });
  if (session.guiRunner) return runMacGuiSigning({ ...options, kind: "codesign", commands });
  const results = [];
  for (const args of commands) {
    const r = run("codesign", args, { cwd, env, encoding: "utf8", stdio: ["inherit", "pipe", "pipe"], shell: false, timeout: CODESIGN_LIMIT_MS });
    // A codesign that does not finish within its limit is stopped by the spawn; it is reported as status 124 with the reason named.
    const timedOut = r.error?.code === "ETIMEDOUT" || (r.signal && r.status === null);
    results.push(timedOut ? { ...r, status: CODESIGN_TIMEOUT_EXIT, stderr: `codesign did not finish within ${CODESIGN_LIMIT_MS / 1000} s and was stopped (${args[0]})` } : r);
    if (r.error || r.status !== 0) break;
  }
  return results;
}

export function runMacGuiNotarization({ kind = "notarize", file, profile = "apple-dev-notary", app, validateOnly,
  cwd = process.cwd(), env = process.env, run = spawnSync, io = fs, home = os.userInfo().homedir,
  uid = process.getuid?.(), username = os.userInfo().username, allowedRoots, timeoutMs = NOTARIZATION_TIMEOUT_MS,
  request = requestSigningAgentSync, install = installSigningAgent } = {}) {
  if (!["notarize", "staple"].includes(kind) || !Number.isInteger(timeoutMs) || timeoutMs < 1 || timeoutMs > MAX_NOTARIZATION_TIMEOUT_MS) throw new TypeError("Invalid notarization request or timeout");
  if (kind === "notarize" && (typeof profile !== "string" || !/^[A-Za-z0-9][A-Za-z0-9_. -]{0,127}$/.test(profile))) throw new TypeError("Notarization requires a profile name only");
  requireMacGuiSession({ run, uid });
  const paths = signingAgentPaths(home);
  let roots = allowedRoots ?? defaultSigningRoots(home, env.RIGHTKIT_MANAGED_ROOT, [], env);
  if (!allowedRoots && io.existsSync(paths.config)) {
    privatePath(paths.config, 0o600, { io, uid });
    roots = JSON.parse(io.readFileSync(paths.config, "utf8")).roots;
  }
  const plan = { schema: 1, type: kind, path: path.resolve(file), cwd: path.resolve(cwd),
    allowedRoots: roots.filter((root) => io.existsSync(root)), timeoutMs,
    ...(kind === "notarize" ? { profile, staple: true, ...(app ? { app: path.resolve(app) } : {}) } : { validateOnly: validateOnly === true }) };
  const copies = agentCopies({ io, run, home, roots: plan.allowedRoots });
  try {
    plan.path = copies.stage(plan.path);
    if (plan.app) plan.app = copies.stage(plan.app);
    return notarizeThroughAgent({ kind, plan, copies, home, username, uid, run, io, env, request, install, timeoutMs });
  } finally { copies.cleanup(); }
}

function notarizeThroughAgent({ kind, plan, copies, home, username, uid, run, io, env, request, install, timeoutMs }) {
  const options = { home, timeoutMs: timeoutMs + 5000 };
  let report;
  try { report = request(plan, options); }
  catch (error) {
    let missing = error.code === "MAC_SIGNING_AGENT_UNAVAILABLE";
    if (error.code === "MAC_SIGNING_AGENT_PROTOCOL") {
      const health = request({ schema: 1, type: "health" }, { home, timeoutMs: 1500 });
      missing = !health.capabilities?.includes(kind);
    }
    if (!missing) throw error;
    install({ home, username, uid, run, io, managedRoot: env.RIGHTKIT_MANAGED_ROOT });
    report = request(plan, options);
  }
  validateNotaryAgentReport(report);
  const targets = kind === "staple" ? [plan.path] : [...new Set([...( /\.(dmg|pkg)$/i.test(plan.path) ? [plan.path] : []), ...(plan.app ? [plan.app] : [])])];
  const canonical = (value) => (io.realpathSync.native ?? io.realpathSync)(value);
  if (!report.ok || (kind === "notarize" && (report.notarization.status !== "Accepted" || !report.notarization.id
    || !report.steps.some((step) => step.step === "submit" && step.exitCode === 0)))
    || report.stapling.length !== targets.length || targets.some((target) => !report.stapling.some((item) => item.file === canonical(target)
      && report.steps.some((step) => step.step === "validate" && step.file === item.file && step.exitCode === 0)
      && (kind !== "notarize" || report.steps.some((step) => step.step === "staple" && step.file === item.file && step.exitCode === 0))))
    || report.steps.some((step) => step.step !== "probe" && step.exitCode !== 0)) {
    throw new MacSigningSessionError("MAC_SIGNING_AGENT_PROTOCOL", "Signing agent returned incomplete notarization or stapling evidence");
  }
  if (!copies.copies.length) return report;
  // Stapling wrote the ticket into the copies: move them back, and report the originals' paths.
  const back = new Map(copies.copies.map(({ source, target }) => [canonical(target), canonical(source)]));
  for (const { source, target } of copies.copies) if (!plan.validateOnly && targets.includes(target)) copies.putBack(target, source);
  const original = (file) => back.get(file) ?? file;
  return { ...report, stapling: report.stapling.map((item) => ({ ...item, file: original(item.file) })),
    steps: report.steps.map((step) => (step.file ? { ...step, file: original(step.file) } : step)) };
}

export function signMacUpdaterFiles(files, options = {}) {
  const { cwd = process.cwd(), env = process.env, run = spawnSync, username = os.userInfo().username } = options;
  refuseManagedEnvSecrets(env, ["TAURI_SIGNING_PRIVATE_KEY", "TAURI_SIGNING_PRIVATE_KEY_PASSWORD"]);
  const commands = files.map((file) => ["exec", "tauri", "signer", "sign", file]);
  const signingEnv = { ...env, TAURI_SIGNING_PRIVATE_KEY_PASSWORD: env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD ?? "" };
  if (env.SSH_CONNECTION || env.SSH_TTY || env.SSH_CLIENT || (!signingEnv.TAURI_SIGNING_PRIVATE_KEY && detectMacSigningSession({ env, run }).guiRunner)) {
    return runMacGuiSigning({ ...options, kind: "updater", files });
  }
  if (!signingEnv.TAURI_SIGNING_PRIVATE_KEY) {
    const key = run("security", ["find-generic-password", "-a", username, "-s", "rightsuite-updater-key", "-w"], capture);
    if (key.error || key.status !== 0 || !String(key.stdout ?? "").trim()) {
      throw new MacSigningSessionError("MAC_SIGNING_UPDATER_KEY_UNAVAILABLE", "Shared updater key unavailable in Keychain service rightsuite-updater-key");
    }
    signingEnv.TAURI_SIGNING_PRIVATE_KEY = String(key.stdout).trim();
  }
  const results = [];
  for (const args of commands) {
    const r = run("pnpm", args, { cwd, env: signingEnv, encoding: "utf8", stdio: "pipe", shell: false });
    if (r.error || r.status !== 0) throw new MacSigningSessionError("MAC_SIGNING_UPDATER_FAILED", `Updater signing failed (exit ${r.status ?? "unavailable"})`);
    results.push({ status: 0, stdout: "", stderr: "" });
  }
  return results;
}
