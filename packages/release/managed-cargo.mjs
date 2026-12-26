import { discoverBrokerSocket, managedControlCandidates, managedRuntimeClient, resolveManagedRoots } from './managed-roots.mjs';
import { createHash, randomUUID } from "node:crypto";
import { homedir, userInfo } from "node:os";
import { closeSync, existsSync, mkdirSync, openSync, readFileSync, readSync, realpathSync, rmSync, statSync, writeFileSync } from "node:fs";
import path from "node:path";
import { spawn as spawnProcess, spawnSync } from "./background-process.mjs";
import { CARRIER_MISSING_CODE, carriedCargoMapOf, runStageCargo, runStageCargoAsync } from "./stage-seam.mjs";
import { underGateStep } from "./gate-step-env.mjs";

export const directPlatform = (platform = process.platform) => platform !== "darwin" && platform !== "win32";

export const LINUX_BROKER_CLIENT_ENV = "RIGHTKIT_LINUX_BROKER_CLIENT";
export const LINUX_BROKER_SOCKET_ENV = "RIGHTKIT_LINUX_BROKER_SOCKET";
export const LINUX_BROKER_CLIENT_SHA256_ENV = "RIGHTKIT_LINUX_BROKER_CLIENT_SHA256";
export const LINUX_BROKER_ROUTE = "linux-broker";
export const LINUX_BROKER_REFUSAL = "RK_LINUX_BROKER_UNAVAILABLE";

export const linuxBrokerDeclared = (env = process.env, platform = process.platform) =>
  directPlatform(platform) && [LINUX_BROKER_CLIENT_ENV, LINUX_BROKER_SOCKET_ENV, LINUX_BROKER_CLIENT_SHA256_ENV].some((name) => env?.[name] !== undefined);

export const NO_BROKER_ENV = "RIGHTKIT_GATE_NO_BROKER";
// No broker for this run. Two things say so: a recorded broker exception of a RightKit gate run, and a step the RustRight
// gate runs. A gate step is the gate's build already (its target, its stand-in, its job tokens); the machine's old
// broker, its client and its cargo shim take no part in it, whether or not they are still installed (orthic#36 item 140
// follow-up). Everything that routes a command reads this one answer: the build door (build-launch.mjs), `rustright`
// as a command (command-resolve.mjs), runCargoSync, directHost, and brokerManagedHost (cargo-contract.mjs).
export const gateNoBroker = (env = process.env) => Boolean((env?.[NO_BROKER_ENV] && env?.RK_GATE_RUN) || underGateStep(env));

export const directHost = (platform = process.platform, env = process.env) => (directPlatform(platform) && !linuxBrokerDeclared(env, platform)) || gateNoBroker(env);

const sha256Cache = new Map();
const LINUX_ROUTE_FS = Object.freeze({
  realpath: (p) => realpathSync.native(p),
  stat: (p) => statSync(p),
  uid: () => (typeof process.getuid === "function" ? process.getuid() : -1),
  digest: (real, meta) => {
    const key = `${real}\0${meta.dev}\0${meta.ino}\0${meta.size}\0${meta.mtimeMs}`;
    if (!sha256Cache.has(key)) sha256Cache.set(key, createHash("sha256").update(readFileSync(real)).digest("hex"));
    return sha256Cache.get(key);
  },
});

function untrustedChain(real, ops, uid, { entryMode = true } = {}) {
  const parts = real.split("/").filter(Boolean);
  let at = "";
  for (let i = -1; i < parts.length; i += 1) {
    if (i >= 0) at = `${at}/${parts[i]}`;
    const here = at || "/";
    const last = i === parts.length - 1;
    let meta;
    try { meta = ops.stat(here); } catch (e) { return `${here} cannot be inspected (${e.code ?? e.message})`; }
    if (meta.uid !== 0 && meta.uid !== uid) return `${here} is owned by uid ${meta.uid}, neither root nor the gate's user`;
    const stickyShared = !last && meta.uid === 0 && (meta.mode & 0o1000) !== 0;
    if ((!last || entryMode) && (meta.mode & 0o022) !== 0 && !stickyShared) return `${here} is group- or world-writable`;
  }
  return null;
}

export function resolveLinuxBrokerRoute({ env = process.env, platform = process.platform, fsOps } = {}) {
  if (!linuxBrokerDeclared(env, platform)) return { declared: false };
  const ops = { ...LINUX_ROUTE_FS, ...fsOps };
  const refuse = (problem) => ({ declared: true, ok: false, code: LINUX_BROKER_REFUSAL, problem: `${LINUX_BROKER_REFUSAL}: the declared Linux broker route cannot be used: ${problem}; nothing compiled and cargo never runs direct around a declared broker` });
  const absolute = (name) => {
    const value = env[name];
    if (typeof value !== "string" || !value) return { problem: `${name} is ${value === undefined ? "not set" : "empty"} (a declared route needs both ${LINUX_BROKER_CLIENT_ENV} and ${LINUX_BROKER_SOCKET_ENV})` };
    if (!path.posix.isAbsolute(value) || value.split("/").includes("..") || value.includes("\0")) return { problem: `${name} must be an absolute path with no '..' (got ${JSON.stringify(value.slice(0, 120))})` };
    return { value };
  };
  const uid = ops.uid();
  const c = absolute(LINUX_BROKER_CLIENT_ENV); if (c.problem) return refuse(c.problem);
  const k = absolute(LINUX_BROKER_SOCKET_ENV); if (k.problem) return refuse(k.problem);
  let client; let clientMeta;
  try { client = ops.realpath(c.value); clientMeta = ops.stat(client); } catch (e) { return refuse(`the client ${c.value} cannot be resolved (${e.code ?? e.message})`); }
  if (!clientMeta.isFile?.()) return refuse(`the client ${client} is not a regular file`);
  if ((clientMeta.mode & 0o111) === 0) return refuse(`the client ${client} is not executable`);
  const clientProblem = untrustedChain(client, ops, uid);
  if (clientProblem) return refuse(`the client is not trusted: ${clientProblem}`);
  let socket; let socketMeta;
  try { socket = ops.realpath(k.value); socketMeta = ops.stat(socket); } catch (e) { return refuse(`the broker endpoint ${k.value} does not exist or cannot be inspected (${e.code ?? e.message}); the broker is not running here`); }
  if (!socketMeta.isSocket?.()) return refuse(`the broker endpoint ${socket} is not a unix socket`);
  const socketProblem = untrustedChain(socket, ops, uid, { entryMode: false });
  if (socketProblem) return refuse(`the broker endpoint is not trusted: ${socketProblem}`);
  for (const other of ["RUSTRIGHT_BUILD_BROKER_SOCKET", "RIGHTKIT_BUILD_BROKER_SOCKET"]) {
    if (typeof env[other] === "string" && env[other] !== "" && env[other] !== k.value && env[other] !== socket) return refuse(`${other} names another endpoint (${env[other]}); one route is declared, so the choice is ambiguous`);
  }
  let clientSha256;
  try { clientSha256 = ops.digest(client, clientMeta); } catch (e) { return refuse(`the client ${client} cannot be read for its identity (${e.code ?? e.message})`); }
  const pinned = env[LINUX_BROKER_CLIENT_SHA256_ENV];
  if (pinned === undefined || pinned === "") return refuse(`${LINUX_BROKER_CLIENT_SHA256_ENV} is not set (the declared client's SHA-256 is required; the client ${client} has ${clientSha256})`);
  if (!/^[0-9a-f]{64}$/i.test(String(pinned))) return refuse(`${LINUX_BROKER_CLIENT_SHA256_ENV} is not a SHA-256 digest`);
  if (String(pinned).toLowerCase() !== clientSha256) return refuse(`the client ${client} has digest ${clientSha256}, not the pinned ${String(pinned).toLowerCase()}`);
  return { declared: true, ok: true, client, socket, clientSha256 };
}

const MANAGED_AGENT_BIN = /(?:^|\/)(?:\.rightkit-managed|\.rustright|rightkitmanagedagent|rightkit\/build-control|rustright\/build-control)\/agent-bin\/?$/i;
function fileHead(file) {
  let fd = null;
  try { fd = openSync(file, "r"); const b = Buffer.alloc(4096); const n = readSync(fd, b, 0, 4096, 0); return b.subarray(0, n).toString("latin1"); }
  catch { return ""; } finally { if (fd !== null) try { closeSync(fd); } catch {  } }
}

export function isGateCargoWrapper(file, readHead = fileHead) {
  const head = readHead(file);
  return head.startsWith("#!/bin/sh\n") && head.includes("cargo-target-shim.mjs") && head.includes(" --map ");
}

export function realCargoOf(candidates, readHead = fileHead, readMap = (file) => JSON.parse(readFileSync(file, "utf8"))) {
  for (const c of candidates) {
    if (!path.isAbsolute(c)) continue;
    if (!isGateCargoWrapper(c, readHead)) return c;
    try {
      const at = /--map '([^']+)'/.exec(readHead(c));
      const wrapped = at ? readMap(at[1]).realCargo : null;
      if (typeof wrapped === "string" && path.isAbsolute(wrapped) && !isGateCargoWrapper(wrapped, readHead)) return wrapped;
    } catch {  }
  }
  return undefined;
}

const BROKER_PLUGIN_TOOLS = Object.freeze(["cargo-deny", "cargo-audit", "cargo-about", "cargo-outdated", "cargo-machete", "cargo-upgrade", "cargo-set-version"]);
export function brokerToolchain({ env = process.env, platform = process.platform, readFile = (f) => readFileSync(f, "utf8"), exists = existsSync } = {}) {
  let roots; try { roots = resolveManagedRoots({ env, platform }); } catch { return null; }
  const paths = platform === "win32" ? path.win32 : path.posix;
  for (const file of [roots.configPath, roots.dataRoot ? paths.join(roots.dataRoot, "config.json") : null].filter(Boolean)) {
    let config; try { if (!exists(file)) continue; config = JSON.parse(readFile(file)); } catch { continue; }
    const tools = Array.isArray(config?.tools) ? config.tools : [];
    const byId = new Map(tools.filter((t) => t && typeof t.id === "string" && typeof t.path === "string").map((t) => [t.id, t]));
    const cargo = byId.get("cargo");
    if (!cargo || !exists(cargo.path)) continue;
    const dirOf = (t) => (typeof t.root === "string" && t.root ? t.root : paths.dirname(t.path));
    const dirs = [dirOf(cargo), ...BROKER_PLUGIN_TOOLS.map((id) => byId.get(id)).filter((t) => t && exists(t.path)).map(dirOf)];
    return { cargo: cargo.path, dirs: [...new Set(dirs)], config: file };
  }
  return null;
}

export function directCargoPath({ env = process.env, exists = existsSync, readHead = fileHead, platform = process.platform, gateWrappers = false, broker = brokerToolchain({ env, platform, exists }) } = {}) {
  const win = platform === "win32";
  const norm = (d) => (win ? String(d).replaceAll("\\", "/") : d);
  const configured = env.RIGHTKIT_MANAGED_AGENT_BIN ? path.posix.resolve(norm(env.RIGHTKIT_MANAGED_AGENT_BIN)) : null;
  const kept = []; const dropped = []; let cargo = null;
  for (const dir of String(env.PATH ?? "").split(win ? ";" : ":").filter(Boolean)) {
    const candidates = win ? ["cargo.exe", "cargo.cmd", "cargo.bat", "cargo"].map((n) => path.win32.join(dir, n)) : [path.posix.join(dir, "cargo")];
    const found = candidates.find((c) => exists(c));
    const isShim = Boolean(found) && (MANAGED_AGENT_BIN.test(norm(dir)) || (configured && path.posix.resolve(norm(dir)) === configured) || /cargo-guard\.mjs|rustright/i.test(readHead(found)) || (gateWrappers && isGateCargoWrapper(found, readHead)));
    if (isShim) { dropped.push(dir); continue; }
    kept.push(dir);
    if (!cargo && found) cargo = found;
  }
  if (broker) return { path: [...broker.dirs, ...kept.filter((d) => !broker.dirs.includes(d))].join(win ? ";" : ":"), dropped, cargo: broker.cargo, broker: broker.config };
  return { path: kept.join(win ? ";" : ":"), dropped, cargo };
}

export function nonCompilingCargoEnv(env = process.env, platform = process.platform) {
  const pathKey = platform === "win32" ? (Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "Path") : "PATH";
  const direct = directCargoPath({ env: { ...env, PATH: env[pathKey] }, platform, gateWrappers: true });
  return { ...env, [pathKey]: direct.path };
}

export function directCargoEnv(env = process.env, platform = process.platform, exists = existsSync) {
  if (!directHost(platform, env)) return env;
  const direct = directCargoPath({ env, exists });
  return direct.dropped.length ? { ...env, PATH: direct.path } : env;
}

export { managedRuntimeClient };

export function managedRuntimeCommand(client, args) {
  return { command: client, args };
}

export function acquireManagedRunLease({ command, env = process.env, platform = process.platform, exists = existsSync, pid = process.pid } = {}) {
  const client = managedRuntimeClient(env, platform, exists);
  if (!client) return { path: null, release() {} };
  const runs = path.join(resolveManagedRoots({ env, platform }).buildControl, "global", "runs");
  const file = path.join(runs, `${pid}-${randomUUID()}.json`);
  try {
    mkdirSync(runs, { recursive: true });
    writeFileSync(file, `${JSON.stringify({ pid, command, startedAt: new Date().toISOString() })}\n`, { flag: "wx" });
  } catch (error) {
    console.warn(`right-release: could not record managed run lease (${error.message}); runtime cutover is not blocked for this run`);
    return { path: null, release() {} };
  }
  return { path: file, release() { rmSync(file, { force: true }); } };
}

export function managedHost(env, platform = process.platform) {
  if (directPlatform(platform)) return linuxBrokerDeclared(env, platform);
  return Boolean(env.RUSTRIGHT_BUILD_BROKER_SOCKET || env.RIGHTKIT_BUILD_BROKER_SOCKET)
    || /(?:^|[;:])[^;:]*[/\\](?:\.rightkit-managed|\.rustright|rightkitmanagedagent|rightkit[/\\]build-control|rustright[/\\]build-control)[/\\]agent-bin(?:[;:]|$)/i.test(String(env.PATH ?? ""));
}

function carriedSeam(args, options, { platform, spawn }) {
  if (directHost(platform, options.env ?? process.env)) return null;
  const carried = carriedCargoMapOf(options.env ?? process.env);
  if (!carried) return null;
  if (carried.error) return { status: 101, signal: null, stdout: "", stderr: `rightkit-gate: ${CARRIER_MISSING_CODE}: ${carried.error}\n`, error: Object.assign(new Error(`${CARRIER_MISSING_CODE}: ${carried.error}`), { code: CARRIER_MISSING_CODE }) };
  return runStageCargo(args, options, { map: carried.map, spawn });
}

export function brokerClientRoute({ env = process.env, platform = process.platform, exists = existsSync, fsOps, linuxRoute = resolveLinuxBrokerRoute, installedClient = managedRuntimeClient, socketOf = discoverBrokerSocket } = {}) {
  const linux = linuxRoute({ env, platform, fsOps });
  if (linux.declared) return linux.ok ? { client: linux.client, env: { ...env, RUSTRIGHT_BUILD_BROKER_SOCKET: linux.socket }, mapUnavailable: true } : { refusal: linux.problem };
  const client = installedClient(env, platform, exists);
  if (!client) return null;
  const socket = socketOf(env, { platform, exists });
  if (platform === 'darwin' && (!socket || !exists(socket))) return { refusal: 'RightKit broker socket is unavailable' };
  return { client, env: socket ? { ...env, RUSTRIGHT_BUILD_BROKER_SOCKET: socket } : env, mapUnavailable: platform === 'darwin' };
}

// `update` serves only the pin updater (deps-cargo-lock.mjs): exact versions, primary checkout, no other file changed. Any other lock
// write goes through the gate.
const NON_COMPILING_CARGO = new Set(['metadata', 'fetch', 'tree', 'locate-project', 'pkgid', 'verify-project', 'read-manifest', 'about', 'update']);

export function runCargoSync(args, options = {}, { platform = process.platform, exists = existsSync, spawn = spawnSync, fsOps } = {}) {
  const env = options.env ?? process.env;
  if (NON_COMPILING_CARGO.has(args[0])) return spawn("cargo", args, { ...options, env: directCargoEnv(env, platform, exists) });
  const seam = carriedSeam(args, options, { platform, spawn });
  if (seam) return seam;
  if (gateNoBroker(env)) return spawn("cargo", args, { ...options, env: directCargoEnv(env, platform, exists) });
  const route = brokerClientRoute({ env, platform, exists, fsOps });
  if (route?.refusal) return unavailable(route.refusal);
  if (route) {
    const invocation = managedRuntimeCommand(route.client, ["cargo", ...args]);
    const result = spawn(invocation.command, invocation.args, { ...options, env: route.env });
    if (route.mapUnavailable && result.status !== 0 && /RK_BROKER_UNAVAILABLE|RightKit broker (?:unavailable|endpoint is not configured)/i.test(String(result.stderr ?? ''))) {
      return { ...result, error: unavailable(String(result.stderr).trim()).error };
    }
    return result;
  }
  const hostedCi = env.GITHUB_ACTIONS === 'true' && !managedHost(env, platform);
  if ((platform === 'darwin' && !hostedCi) || (managedHost(env, platform) && platform === 'win32')) return unavailable('installed RightKit runtime client is unavailable for managed Cargo metadata');
  return spawn("cargo", args, directPlatform(platform) ? { ...options, env: directCargoEnv(env, platform, exists) } : options);
}

function unavailable(message) {
  return { status: null, stdout: "", stderr: message, error: Object.assign(new Error(message), { code: 'RK_BROKER_UNAVAILABLE' }) };
}

export function spawnCollect(command, args, options = {}, { spawnAsync = spawnProcess } = {}) {
  const { timeout, maxBuffer = 512 * 1024 * 1024, encoding: _encoding, stdio: _stdio, ...rest } = options;
  return new Promise((resolve) => {
    let child;
    try { child = spawnAsync(command, args, { ...rest, stdio: ["ignore", "pipe", "pipe"] }); } catch (error) { resolve({ status: null, signal: null, stdout: "", stderr: "", error }); return; }
    const out = []; const err = [];
    let size = 0; let settled = false; let timer; let failure;
    const finish = (result) => { if (settled) return; settled = true; clearTimeout(timer); resolve(result); };
    const take = (chunks) => (chunk) => {
      size += chunk.length;
      if (size > maxBuffer) { failure ??= new Error(`output exceeded maxBuffer (${maxBuffer} bytes)`); child.kill("SIGKILL"); return; }
      chunks.push(chunk);
    };
    child.stdout.on("data", take(out));
    child.stderr.on("data", take(err));
    child.on("error", (error) => finish({ status: null, signal: null, stdout: "", stderr: "", error }));
    child.on("close", (status, signal) => finish({
      status, signal, stdout: Buffer.concat(out).toString("utf8"), stderr: Buffer.concat(err).toString("utf8"), error: failure,
    }));
    if (timeout) timer = setTimeout(() => { failure ??= new Error(`timed out after ${timeout}ms`); child.kill("SIGKILL"); }, timeout);
  });
}

const carriedSeamActive = (args, options, { platform = process.platform } = {}) => !directHost(platform, options.env ?? process.env) && Boolean(carriedCargoMapOf(options.env ?? process.env));
// Whether a cargo call made with this environment goes to the broker through a snapshot stage's carried seam.
export const cargoSeamCarried = (env, platform = process.platform) => carriedSeamActive([], { env }, { platform });

export async function runCargoAsync(args, options = {}, deps = {}) {
  const { spawnAsync = spawnCollect, ...syncDeps } = deps;
  if (carriedSeamActive(args, options, syncDeps)) {
    // A compiling call in a snapshot stage goes to the broker without blocking the gate, so the stage can queue its next job
    // (GC-A35). Non-compiling reads and an unreadable carrier answer exactly as the synchronous call does.
    const carried = carriedCargoMapOf(options.env ?? process.env);
    if (NON_COMPILING_CARGO.has(args[0]) || !carried || carried.error) return runCargoSync(args, options, syncDeps);
    return runStageCargoAsync(args, options, { map: carried.map, ...(syncDeps.spawn ? { spawn: syncDeps.spawn } : {}), spawnAsync });
  }
  let chosen;
  const probe = runCargoSync(args, options, { ...syncDeps, spawn: (command, commandArgs, commandOptions) => { chosen = { command, args: commandArgs, options: commandOptions }; return { status: 0, stdout: "", stderr: "" }; } });
  if (!chosen) return probe;
  const result = await spawnAsync(chosen.command, chosen.args, chosen.options);
  const platform = syncDeps.platform ?? process.platform;
  if ((platform === 'darwin' || linuxBrokerDeclared(options.env ?? process.env, platform)) && result.status !== 0 && /RK_BROKER_UNAVAILABLE|RightKit broker (?:unavailable|endpoint is not configured)/i.test(String(result.stderr ?? ''))) {
    return { ...result, error: unavailable(String(result.stderr).trim()).error };
  }
  return result;
}
