import { resolveManagedRoots } from './managed-roots.mjs';
import * as fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { spawnSync } from "./background-process.mjs";
import { AGENT_LABEL, signingAgentPaths, defaultSigningRoots, ensurePrivateDirectory, privatePath, isDedicatedRoot, SigningAgentError } from "./rightkit-signing-agent.mjs";
import { requestSigningAgentSync } from "./signing-agent-client.mjs";

const capture = { encoding: "utf8", stdio: "pipe", shell: false, timeout: 10000 };
function sleepMs(ms) { Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms); }

export function requireMacGuiSession({ run = spawnSync, uid = process.getuid?.() } = {}) {
  const session = run("/bin/launchctl", ["print", `gui/${uid}`], capture);
  if (session.error || session.status !== 0) throw new SigningAgentError("MAC_SIGNING_NO_GUI_SESSION", `No logged-in Aqua session for uid ${uid}`);
}
const xml = (value) => String(value).replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;").replaceAll("'", "&apos;");
export function signingAgentPlist({ paths, node = process.execPath, home }) {
  return `<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0"><dict>
<key>Label</key><string>${AGENT_LABEL}</string>
<key>ProgramArguments</key><array><string>${xml(node)}</string><string>${xml(path.join(paths.runtime, "rightkit-signing-agent.mjs"))}</string></array>
<key>LimitLoadToSessionType</key><string>Aqua</string>
<key>RunAtLoad</key><true/><key>KeepAlive</key><true/>
<key>ProcessType</key><string>Background</string>
<key>ThrottleInterval</key><integer>10</integer>
<key>Umask</key><integer>63</integer>
<key>EnvironmentVariables</key><dict><key>HOME</key><string>${xml(home)}</string></dict>
<key>StandardOutPath</key><string>/dev/null</string>
<key>StandardErrorPath</key><string>/dev/null</string>
</dict></plist>\n`;
}
export const SIGNING_AGENT_RUNTIME_FILES = Object.freeze(["rightkit-signing-agent.mjs", "background-process.mjs", "codesign-argv.mjs", "managed-roots.mjs"]);
// The runtime files of an installed agent that differ from this package's copies. A stale agent (Prana, 18 December 2026: a
// 29 November copy) refuses newer clients in ways that look like protocol errors, so admission names it before a build.
export function staleSigningAgentFiles({ home = os.userInfo().homedir, io = fs } = {}) {
  const { runtime } = signingAgentPaths(home);
  if (!io.existsSync(runtime)) return [];
  return SIGNING_AGENT_RUNTIME_FILES.filter((name) => {
    const installed = path.join(runtime, name);
    if (!io.existsSync(installed)) return true;
    return !io.readFileSync(installed).equals(io.readFileSync(new URL(`./${name}`, import.meta.url)));
  });
}
// The running agent is stopped before its files are written. If anything fails after the stop, the agent is started again from its plist
// (best effort), so that a failed install does not leave the machine without an agent.
export function installSigningAgent(options = {}) {
  const state = { stopped: false };
  try { return installSigningAgentOnce(options, state); }
  catch (error) {
    if (!state.stopped) throw error;
    const { home = os.userInfo().homedir, uid = process.getuid?.(), run = spawnSync } = options;
    const again = run("/bin/launchctl", ["bootstrap", `gui/${uid}`, signingAgentPaths(home).plist], capture);
    const restarted = !again.error && again.status === 0;
    error.message = `${error.message}; the previous signing agent ${restarted ? "was started again" : "could not be started again: start it with right-release signing-agent install"}`;
    throw error;
  }
}

function installSigningAgentOnce({ home = os.userInfo().homedir, username = os.userInfo().username,
  uid = process.getuid?.(), platform = process.platform, run = spawnSync, io = fs, node = process.execPath,
  managedRoot = resolveManagedRoots({ home }).gateRoot, cargoTargetDirs = [], health = requestSigningAgentSync,
  now = Date.now, sleep = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms) } = {}, state = { stopped: false }) {
  if (platform !== "darwin") throw new SigningAgentError("MAC_SIGNING_AGENT_PLATFORM", "Signing agent requires macOS");
  requireMacGuiSession({ run, uid });
  const paths = signingAgentPaths(home);
  ensurePrivateDirectory(paths.directory, { io, uid });
  ensurePrivateDirectory(paths.runtime, { io, uid });
  ensurePrivateDirectory(path.join(paths.directory, "requests"), { io, uid });
  ensurePrivateDirectory(path.join(paths.directory, "tmp"), { io, uid });
  if (!isDedicatedRoot(managedRoot, home)) throw new SigningAgentError("MAC_SIGNING_AGENT_PATH_DENIED", "Managed signing root must be a dedicated absolute directory");
  const found = run("/usr/bin/which", ["pnpm"], capture);
  const pnpm = String(found.stdout ?? "").trim();
  if (found.error || found.status !== 0 || !path.isAbsolute(pnpm) || pnpm.includes("\n")) throw new SigningAgentError("MAC_SIGNING_AGENT_INSTALL_FAILED", "Provisioned pnpm executable is unavailable");
  for (const root of cargoTargetDirs) {
    if (!isDedicatedRoot(root, home)) throw new SigningAgentError("MAC_SIGNING_AGENT_PATH_DENIED", "Cargo target root must be a dedicated absolute directory");
  }
  // The running agent is stopped before its files are replaced: a failed stop must leave the old files in place.
  const loaded = run("/bin/launchctl", ["print", `gui/${uid}/${AGENT_LABEL}`], capture);
  if (!loaded.error && loaded.status === 0) {
    const stopped = run("/bin/launchctl", ["bootout", `gui/${uid}/${AGENT_LABEL}`], capture);
    if (stopped.error || stopped.status !== 0) throw new SigningAgentError("MAC_SIGNING_AGENT_INSTALL_FAILED", "Could not stop existing signing agent");
    state.stopped = true;
    const gone = now() + 10000;
    let stillLoaded = true;
    while (now() < gone) {
      const still = run("/bin/launchctl", ["print", `gui/${uid}/${AGENT_LABEL}`], capture);
      if (still.error || still.status !== 0) { stillLoaded = false; break; }
      sleepMs(100);
    }
    if (stillLoaded) throw new SigningAgentError("MAC_SIGNING_AGENT_INSTALL_FAILED", "The running signing agent did not stop within 10 s; its files were left in place");
  }
  for (const name of SIGNING_AGENT_RUNTIME_FILES) {
    const target = path.join(paths.runtime, name);
    if (io.existsSync(target)) privatePath(target, 0o600, { io, uid });
    io.writeFileSync(target, io.readFileSync(new URL(`./${name}`, import.meta.url)), { mode: 0o600 });
  }
  if (io.existsSync(paths.config)) privatePath(paths.config, 0o600, { io, uid });
  const temp = run("/usr/bin/getconf", ["DARWIN_USER_TEMP_DIR"], capture);
  const directory = String(temp.stdout ?? "").trim();
  const temporaryRoots = [];
  if (!temp.error && temp.status === 0 && path.isAbsolute(directory) && !directory.includes("\n")) {
    temporaryRoots.push(path.resolve(directory));
    try { temporaryRoots.push((io.realpathSync.native ?? io.realpathSync)(directory)); } catch {}
  }
  io.writeFileSync(paths.config, JSON.stringify({ schema: 1, home, username, pnpm,
    roots: defaultSigningRoots(home, path.resolve(managedRoot), [...cargoTargetDirs.map((root) => path.resolve(root)), ...temporaryRoots]),
    environmentPath: [...new Set([path.dirname(node), path.dirname(pnpm), "/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/usr/sbin", "/sbin"])].join(":") }), { mode: 0o600 });
  ensurePrivateDirectory(path.dirname(paths.plist), { io, uid });
  if (io.existsSync(paths.plist)) privatePath(paths.plist, 0o600, { io, uid });
  io.writeFileSync(paths.plist, signingAgentPlist({ paths, node, home }), { mode: 0o600 });
  let boot = run("/bin/launchctl", ["bootstrap", `gui/${uid}`, paths.plist], capture);
  for (let attempt = 0; attempt < 20 && !boot.error && boot.status === 5; attempt++) {
    sleepMs(250);
    boot = run("/bin/launchctl", ["bootstrap", `gui/${uid}`, paths.plist], capture);
  }
  if (boot.error || boot.status !== 0) {
    requireMacGuiSession({ run, uid });
    throw new SigningAgentError("MAC_SIGNING_AGENT_INSTALL_FAILED", `Signing agent bootstrap failed (exit ${boot.status ?? "unavailable"})`);
  }
  const deadline = now() + 10000;
  do {
    try {
      const report = health({ schema: 1, type: "health" }, { home, timeoutMs: 1000 });
      return { schema: 1, installed: true, running: true, pid: report.pid, socket: paths.socket, plist: paths.plist };
    } catch (error) {
      if (!["MAC_SIGNING_AGENT_UNAVAILABLE", "MAC_SIGNING_AGENT_CONNECTION", "MAC_SIGNING_AGENT_TIMEOUT"].includes(error.code)) throw error;
      sleep(100);
    }
  } while (now() < deadline);
  throw new SigningAgentError("MAC_SIGNING_AGENT_INSTALL_FAILED", "Signing agent bootstrapped but health did not become ready");
}
export function signingAgentStatus({ home = os.userInfo().homedir, uid = process.getuid?.(), run = spawnSync,
  io = fs, health = requestSigningAgentSync } = {}) {
  const paths = signingAgentPaths(home);
  const installed = io.existsSync(paths.plist);
  let guiSession = false;
  try { requireMacGuiSession({ run, uid }); guiSession = true; } catch {}
  // Loaded in launchd is asked apart from answering: an agent that is busy with its work is loaded and does not answer the health request in time.
  const printed = run("/bin/launchctl", ["print", `gui/${uid}/${AGENT_LABEL}`], capture);
  const loaded = !printed.error && printed.status === 0;
  try {
    const report = health({ schema: 1, type: "health" }, { home, timeoutMs: 1500 });
    return { schema: 1, installed, guiSession, loaded, running: true, pid: report.pid, socket: paths.socket };
  } catch (error) { return { schema: 1, installed, guiSession, loaded, running: false, code: error.code, socket: paths.socket }; }
}
export function uninstallSigningAgent({ home = os.userInfo().homedir, uid = process.getuid?.(), platform = process.platform, run = spawnSync, io = fs } = {}) {
  if (platform !== "darwin") throw new SigningAgentError("MAC_SIGNING_AGENT_PLATFORM", "Signing agent requires macOS");
  const paths = signingAgentPaths(home);
  const loaded = run("/bin/launchctl", ["print", `gui/${uid}/${AGENT_LABEL}`], capture);
  if (!loaded.error && loaded.status === 0) {
    const result = run("/bin/launchctl", ["bootout", `gui/${uid}/${AGENT_LABEL}`], capture);
    if (result.error || result.status !== 0) throw new SigningAgentError("MAC_SIGNING_AGENT_UNINSTALL_FAILED", "Could not stop signing agent");
  }
  if (io.existsSync(paths.plist)) { privatePath(paths.plist, 0o600, { io, uid }); io.unlinkSync(paths.plist); }
  if (io.existsSync(paths.directory)) { privatePath(paths.directory, 0o700, { io, uid, kind: "directory" }); io.rmSync(paths.directory, { recursive: true, force: true }); }
  return { schema: 1, installed: false, running: false };
}
