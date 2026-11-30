import { brokerManagedHost, managedCargoShimOnPath } from "./cargo-contract.mjs";
import { LINUX_BROKER_ROUTE, directCargoPath, directPlatform, resolveLinuxBrokerRoute } from "./managed-cargo.mjs";

export { directCargoPath, LINUX_BROKER_ROUTE };

export const EXECUTOR_KINDS = Object.freeze(["broker", "refuse", "direct"]);

/**
 * @param {{ forceDirect?: boolean, env?: object, platform?: string, exists?: (p: string) => boolean, which: (cmd: string) => string[], readFile: (p: string) => string, fsOps?: object }} o
 * @returns {{ kind: "broker" | "refuse" | "direct", cargo: string[] | null, problem?: string, code?: string, route?: "linux-broker", client?: string, socket?: string, clientSha256?: string, env?: { PATH?: string, RUSTRIGHT_BUILD_BROKER_SOCKET?: string }, note?: string }}
 */
export function resolveExecutor({ env = process.env, platform = process.platform, exists, which, readFile, fsOps, forceDirect = false, gateWrappers = false }) {
  if (forceDirect || directPlatform(platform)) {
    const linux = forceDirect ? { declared: false } : resolveLinuxBrokerRoute({ env, platform, fsOps });
    if (linux.declared) {
      if (!linux.ok) return { kind: "refuse", cargo: null, route: LINUX_BROKER_ROUTE, code: linux.code, problem: linux.problem };
      return {
        kind: "broker", route: LINUX_BROKER_ROUTE, cargo: [linux.client, "cargo"], client: linux.client, socket: linux.socket, clientSha256: linux.clientSha256,
        env: { RUSTRIGHT_BUILD_BROKER_SOCKET: linux.socket },
        note: `declared Linux broker route: client ${linux.client} (sha256 ${linux.clientSha256.slice(0, 12)}), endpoint ${linux.socket}`,
      };
    }
    const pathKey = platform === "win32" ? Object.keys(env).find((k) => k.toUpperCase() === "PATH") ?? "PATH" : "PATH";
    const direct = directCargoPath({ env: { ...env, PATH: env[pathKey] }, exists, platform, gateWrappers });
    return { kind: "direct", cargo: ["cargo"], ...(direct.dropped.length ? { env: { [pathKey]: direct.path }, note: `${gateWrappers ? "RustRight shims and outer gate cargo wrappers" : "RustRight shims"} taken off PATH for direct cargo: ${direct.dropped.join(", ")}` } : {}), ...(direct.cargo ? {} : { note: `no direct cargo on PATH${direct.dropped.length ? ` (RustRight shims and gate wrappers skipped: ${direct.dropped.join(", ")})` : ""}; cargo scans fail as a missing tool` }) };
  }
  if (which("rustright").length) return { kind: "broker", cargo: ["rustright", "cargo"] };
  const first = which("cargo")[0];
  if (first) {
    try { if (readFile(first).includes("cargo-guard.mjs")) return { kind: "broker", cargo: ["cargo"] }; } catch {  }
  }
  if (managedCargoShimOnPath(env, platform, exists)) return { kind: "broker", cargo: ["cargo"] };
  if (brokerManagedHost(env, platform, exists)) {
    return {
      kind: "refuse",
      cargo: null,
      problem: "this machine is broker-managed (RustRight) but `rustright` is not reachable from this shell; start or repair the broker, then run again. The gate never compiles around the broker",
    };
  }
  return { kind: "direct", cargo: ["cargo"] };
}
