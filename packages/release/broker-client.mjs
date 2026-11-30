import fs from "node:fs";
import path from "node:path";
import { managedRuntimeClient } from "./managed-roots.mjs";
import { currentInterfaceEnv, legacyInterfaceNamesIn } from "./rustright-names.mjs";

export const BROKER_CLIENT_UNRESOLVED = "RK_BROKER_CLIENT_UNRESOLVED";
export const AGENT_SHIM_MARKER = "rustright.build-control.agent-shims.install.v1";
export const AGENT_SHIM_ENV = Object.freeze(["RUSTRIGHT_MANAGED_AGENT_SHIM", "RIGHTKIT_MANAGED_AGENT_SHIM"]);

export class BrokerClientError extends Error {
  constructor(message) { super(message); this.name = "BrokerClientError"; this.code = BROKER_CLIENT_UNRESOLVED; }
}

const SHIM_EXE = /^[A-Za-z]:\\[^"%\r\n<>|&^!*?]+\.exe$/i;
const SHIM_LINES = [
  /^@echo off$/i,
  new RegExp(`^rem ${AGENT_SHIM_MARKER.replaceAll(".", "\\.")}$`),
  /^setlocal$/i,
  /^set "RUSTRIGHT_MANAGED_AGENT_SHIM="$/i,
  /^set "RIGHTKIT_MANAGED_AGENT_SHIM="$/i,
  /^"([^"\r\n]+)" %\*$/,
  /^exit \/b %ERRORLEVEL%$/i,
];

export function parseAgentShim(text, shimPath = "the shim") {
  const lines = String(text).split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
  if (!lines.some((l) => l === `rem ${AGENT_SHIM_MARKER}`)) throw new BrokerClientError(`${shimPath} is not a RustRight agent shim (no ${AGENT_SHIM_MARKER} marker); it is not started through a shell`);
  if (lines.length !== SHIM_LINES.length || !SHIM_LINES.every((re, i) => re.test(lines[i]))) throw new BrokerClientError(`${shimPath} has a shape other than the installed RustRight agent shim; it is not started through a shell`);
  const exe = SHIM_LINES[5].exec(lines[5])[1];
  if (!SHIM_EXE.test(exe)) throw new BrokerClientError(`${shimPath} names ${JSON.stringify(exe)}, which is not an absolute .exe path without shell metacharacters`);
  return exe;
}

export function resolveBrokerClient(client, { platform = process.platform, readFile = (f) => fs.readFileSync(f, "utf8") } = {}) {
  if (platform !== "win32" || !/\.(cmd|bat)$/i.test(String(client))) return { file: client, shim: false };
  let text;
  try { text = readFile(client); } catch (e) { throw new BrokerClientError(`${client} cannot be read to find the RustRight client (${e.message})`); }
  return { file: parseAgentShim(text, client), shim: true };
}

export function withoutAgentShimEnv(env) {
  const out = { ...env };
  for (const key of Object.keys(out)) if (AGENT_SHIM_ENV.includes(key.toUpperCase())) delete out[key];
  return out;
}

export function spawnBrokerClient(spawn, client, args, options = {}, { platform = process.platform, readFile } = {}) {
  let resolved;
  try { resolved = resolveBrokerClient(client, { platform, readFile }); } catch (error) { return { error, status: null, signal: null, stdout: "", stderr: "" }; }
  const baseEnv = options.env ?? process.env;
  const env = legacyInterfaceNamesIn(baseEnv).length ? currentInterfaceEnv(baseEnv) : options.env;
  if (!resolved.shim) return spawn(resolved.file, args, env === options.env ? options : { ...options, env });
  return spawn(resolved.file, args, { ...options, shell: false, env: withoutAgentShimEnv(env ?? process.env) });
}

export function locateBrokerClient({ platform = process.platform, env = process.env, probe, installed = managedRuntimeClient } = {}) {
  if (platform !== "win32") return "rustright";
  let runtime;
  try { runtime = typeof installed === "function" ? installed(env, platform) : undefined; } catch { runtime = undefined; }
  if (typeof runtime === "string" && /\.exe$/i.test(runtime) && path.win32.isAbsolute(runtime)) return runtime;
  if (typeof probe !== "function") throw new BrokerClientError("locating the RustRight client on win32 needs a synchronous spawn (`probe`)");
  const r = probe("where", ["rustright"], { encoding: "utf8", env, windowsHide: true, shell: false, timeout: 20_000 });
  const found = String(r?.stdout ?? "").split(/\r?\n/).map((l) => l.trim()).filter((l) => path.win32.isAbsolute(l));
  return found.find((l) => /\.(cmd|bat)$/i.test(l)) ?? found.find((l) => /\.exe$/i.test(l)) ?? "rustright";
}

export function brokerClientInvocation(command, args, options = {}, { platform = process.platform, probe, readFile, installed } = {}) {
  if (command !== "rustright") return { command, args, options };
  const client = locateBrokerClient({ platform, env: options.env, probe, ...(installed ? { installed } : {}) });
  const resolved = resolveBrokerClient(client, { platform, readFile });
  if (!resolved.shim) return { command: resolved.file, args, options };
  return { command: resolved.file, args, options: { ...options, shell: false, env: withoutAgentShimEnv(options.env ?? process.env) } };
}
