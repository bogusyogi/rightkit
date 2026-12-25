import fs from "node:fs";
import os from "node:os";
import path from "node:path";

export const CROSS_TARGETS = Object.freeze({ linux: "x86_64-unknown-linux-gnu", darwin: "aarch64-apple-darwin", win32: "x86_64-pc-windows-gnu" });
export const ZIG_TARGETS = Object.freeze({ "x86_64-unknown-linux-gnu": "x86_64-linux-gnu", "aarch64-apple-darwin": "aarch64-macos", "x86_64-pc-windows-gnu": "x86_64-windows-gnu" });
export const CROSS_CC_ENV = "RIGHTKIT_CROSS_CC_DIR";

export const HOST_TARGETS = Object.freeze({ "darwin-arm64": "aarch64-apple-darwin", "darwin-x64": "x86_64-apple-darwin", "win32-x64": "x86_64-pc-windows-msvc", "win32-arm64": "aarch64-pc-windows-msvc", "linux-x64": "x86_64-unknown-linux-gnu", "linux-arm64": "aarch64-unknown-linux-gnu" });
export function hostTarget(platform = process.platform, arch = process.arch) {
  const target = HOST_TARGETS[`${platform}-${arch}`];
  if (!target) throw new Error(`no host Rust target for ${platform}-${arch}`);
  return target;
}

// The Windows triple a release on this host builds, whatever system the config is read on.
export function windowsTargetTriple(arch = process.arch) {
  return hostTarget("win32", arch);
}

export function crossTargetsFor(entry = {}, platform = "darwin") {
  if (entry?.crossTargets !== undefined || entry?.crossTargetsSkip !== undefined) throw new Error("ci/gate.config.json crossTargets/crossTargetsSkip is not allowed: a host checks its own target only");
  if (!CROSS_TARGETS[platform]) throw new Error(`no native target for ${platform}`);
  return [];
}

export function crateRunsOn(entry = {}, platform = "darwin") {
  const scope = entry?.platforms;
  if (scope === undefined) return true;
  if (!Array.isArray(scope) || scope.length === 0 || scope.some((p) => !Object.hasOwn(CROSS_TARGETS, p)) || new Set(scope).size !== scope.length) {
    throw new Error(`ci/gate.config.json platforms must be a non-empty list of distinct hosts from ${Object.keys(CROSS_TARGETS).join(", ")}, not ${JSON.stringify(scope)}`);
  }
  if (typeof entry.platformsReason !== "string" || !entry.platformsReason.trim()) throw new Error("ci/gate.config.json platforms needs a non-empty platformsReason (why the crate builds on those hosts only)");
  return scope.includes(platform);
}

export function scopedCrossTargets(entry = {}, platform = "darwin") {
  const targets = crossTargetsFor(entry, platform);
  return Array.isArray(entry?.platforms) ? targets.filter((target) => entry.platforms.some((p) => CROSS_TARGETS[p] === target)) : targets;
}

export function crossCcDir({ env = process.env, exists = fs.existsSync, platform = process.platform, home = os.homedir() } = {}) {
  if (env[CROSS_CC_ENV]) return env[CROSS_CC_ENV];
  const managed = platform === "win32" ? "D:\\.rightkit-managed" : platform === "darwin" ? "/Volumes/D/.rightkit-managed" : path.join(env.XDG_STATE_HOME || path.join(home, ".local", "state"), "rightkit");
  const dir = managed ? path.join(managed, "zig", "cross-cc") : null;
  return dir && exists(dir) ? dir : null;
}

export const PKG_CONFIG_CROSS = "pkg-config-cross";
export const WINDRES_CROSS = "windres-cross";

export function crossCompileEnv(target, dir = crossCcDir(), platform = process.platform, exists = fs.existsSync) {
  if (!dir) return undefined;
  const key = target.replaceAll("-", "_");
  const ext = platform === "win32" ? ".cmd" : "";
  const stub = path.join(dir, `${PKG_CONFIG_CROSS}${ext}`);
  return {
    [`CC_${key}`]: path.join(dir, `cc-${target}${ext}`),
    [`CXX_${key}`]: path.join(dir, `cxx-${target}${ext}`),
    [`AR_${key}`]: path.join(dir, `ar-${target}${ext}`),
    ...(exists(stub) ? { [`PKG_CONFIG_${key}`]: stub, [`PKG_CONFIG_ALLOW_CROSS_${key}`]: "1" } : {}),
    ...(target.endsWith("-windows-gnu") && exists(path.join(dir, WINDRES_CROSS)) ? { [`RC_${key}`]: path.join(dir, WINDRES_CROSS) } : {}),
  };
}

const COMPILE_SUBCOMMANDS = new Set(["build", "b", "check", "c", "clippy", "rustc", "rustdoc", "doc", "d", "test", "t", "bench", "run", "r"]);
export function oneOutput(args, { platform = process.platform, arch = process.arch } = {}) {
  let at = 0;
  if (args[at] === "cargo") at += 1;
  while (at < args.length && (args[at].startsWith("+") || args[at].startsWith("-"))) at += ["--config", "-Z", "-C", "--color"].includes(args[at]) ? 2 : 1;
  if (!COMPILE_SUBCOMMANDS.has(args[at])) return [...args];
  const head = args.slice(0, at + 1); const rest = [];
  const tail = args.slice(at + 1);
  const sep = tail.indexOf("--");
  const own = sep < 0 ? tail : tail.slice(0, sep);
  for (let i = 0; i < own.length; i += 1) {
    const a = own[i];
    if (a === "--release" || a === "-r") continue;
    const asked = a === "--debug" ? "dev" : a === "--profile" ? own[i + 1] : a.startsWith("--profile=") ? a.slice("--profile=".length) : null;
    if (asked !== null) {
      if (asked !== "release") throw new Error(`RK_PROFILE_REFUSED: cargo ${args[at]} asks for the ${JSON.stringify(asked)} profile; only release is allowed (one build output per app, GATE-CONTRACT GC-A07)`);
      if (a === "--profile") i += 1;
      continue;
    }
    rest.push(a);
  }
  const featureLists = rest.flatMap((a, i) => (a === "--features" || a === "-F" ? [rest[i + 1] ?? ""] : a.startsWith("--features=") ? [a.slice("--features=".length)] : []));
  if (featureLists.some((list) => list.split(/[\s,]+/).some((f) => f === "test-mode" || f.endsWith("/test-mode")))) throw new Error(`RK_TEST_MODE_REFUSED: cargo ${args[at]} enables a test-mode feature; tests are isolated by injection (GATE-CONTRACT GC-A09), no build has a test mode`);
  const named = rest.includes("--target") || rest.some((a) => a.startsWith("--target="));
  return [...head, "--profile", "release", ...(named ? [] : ["--target", hostTarget(platform, arch)]), ...rest, ...(sep < 0 ? [] : tail.slice(sep))];
}
