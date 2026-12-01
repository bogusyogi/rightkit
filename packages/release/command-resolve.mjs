import { existsSync, readdirSync, readFileSync, realpathSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { discoverBrokerSocket } from "./managed-roots.mjs";
import { directCargoEnv, directPlatform, gateNoBroker, managedRuntimeClient, managedRuntimeCommand } from "./managed-cargo.mjs";

/** This package's own right-release entry: it comes back through the door for its own children. */
const OWN_RIGHT_RELEASE = fileURLToPath(new URL("./cli/right-release.mjs", import.meta.url));
const DIRECT_TOOLS = new Set(["cargo", "rustc", "rustdoc"]);
export function resolveCommand(command, args, { root, env = process.env, platform = process.platform } = {}) {
  if (command === "node") return { command: process.execPath, args };
  if (command === "right-release") return { command: process.execPath, args: [OWN_RIGHT_RELEASE, ...args] };
  if (command === "pnpm" && ((args[0] === "exec" && args[1] === "right-release") || args[0] === "right-release")) {
    return { command: process.execPath, args: [OWN_RIGHT_RELEASE, ...args.slice(args[0] === "exec" ? 2 : 1)] };
  }
  if (command === "pnpm") return { command: process.execPath, args: [resolvePnpmCli({ root, env }), ...args] };
  if (command === "rightkit") throw new Error("`rightkit` is the retired name of the RustRight client (rustright#91); use rustright (cmd: \"rustright\")");
  if (command === "rustright" && (directPlatform(platform) || gateNoBroker(env))) {
    if (!DIRECT_TOOLS.has(args[0])) throw new Error(`\`rustright ${args[0] ?? ""}\` has no direct form on this ${platform} host (no broker on Linux); only \`rustright cargo|rustc|rustdoc\` map to the toolchain`);
    return { command: args[0], args: args.slice(1), env: directCargoEnv(env, platform) };
  }
  if (command === "rustright") {
    const client = managedRuntimeClient(env);
    if (!client) throw new Error("installed RightKit runtime client is unavailable for development command");
    const socket = discoverBrokerSocket(env);
    const childEnv = !env.RUSTRIGHT_BUILD_BROKER_SOCKET && !env.RIGHTKIT_BUILD_BROKER_SOCKET && existsSync(socket) ? { ...env, RUSTRIGHT_BUILD_BROKER_SOCKET: socket } : undefined;
    return { ...managedRuntimeCommand(client, args), ...(childEnv ? { env: childEnv } : {}) };
  }
  return { command, args };
}
export function resolvePnpmCli({ root, env = process.env } = {}) {
  const candidates = [];
  if (env.npm_execpath && /pnpm/i.test(path.basename(env.npm_execpath))) candidates.push(env.npm_execpath);
  const nodeDir = path.dirname(process.execPath);
  candidates.push(path.join(nodeDir, "node_modules", "corepack", "dist", "pnpm.js"));
  candidates.push(path.join(nodeDir, "node_modules", "pnpm", "bin", "pnpm.cjs"));
  for (let dir = path.resolve(root ?? process.cwd()); ; dir = path.dirname(dir)) {
    const store = path.join(dir, "node_modules", ".pnpm");
    if (existsSync(store)) {
      for (const entry of readdirSync(store).filter((name) => /^pnpm@/.test(name)).sort().reverse()) {
        candidates.push(path.join(store, entry, "node_modules", "pnpm", "bin", "pnpm.cjs"));
      }
    }
    const parent = path.dirname(dir);
    if (parent === dir) break;
  }
  for (const dir of String(env.PATH ?? env.Path ?? "").split(path.delimiter).filter(Boolean)) {
    const shim = path.join(dir, "pnpm.CMD");
    if (!existsSync(shim)) continue;
    const match = /"%~dp0\\([^"]*pnpm(?:\.(?:mjs|cjs|js|exe))?)"/i.exec(readFileSync(shim, "utf8"));
    if (match) candidates.push(path.resolve(dir, match[1]));
  }
  for (const dir of String(env.PATH ?? env.Path ?? "").split(path.delimiter).filter(Boolean)) candidates.push(path.join(dir, "pnpm"));
  for (const candidate of [...candidates]) {
    try {
      const resolved = realpathSync(candidate);
      if (!/pnpm\.(?:mjs|cjs|js)$/i.test(resolved)) candidates.push(path.join(path.dirname(resolved), "bin", "pnpm.mjs"), path.join(path.dirname(resolved), "..", "pnpm", "bin", "pnpm.mjs"));
    } catch {  }
  }
  const selected = candidates.map(resolveJavaScriptEntrypoint).find(Boolean);
  if (!selected) throw new Error("could not resolve pnpm JavaScript CLI entrypoint; install/pin pnpm through Corepack");
  return selected;
}
function resolveJavaScriptEntrypoint(candidate) {
  try {
    const resolved = realpathSync(candidate);
    return /pnpm\.(?:mjs|cjs|js)$/i.test(resolved) && statSync(resolved).isFile() ? resolved : undefined;
  } catch {
    return undefined;
  }
}
