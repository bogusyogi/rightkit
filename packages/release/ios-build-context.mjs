import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import path from "node:path";
import { declaredCargoManifest } from "./native-cargo-layout.mjs";
import { isNativeIosTarget, nativeIosPrepareProblems } from "./release-invocation.mjs";

const RUST_ENV_PREFIXES = ["CARGO_", "RUST", "SCCACHE_", "RIGHT_RELEASE_CACHE_OWNER"];
const RUST_ENV_KEEP = new Set(["CARGO_BUILD_JOBS", "CARGO_JOBS", "RUST_TEST_THREADS", "CARGO_HOME"]);
const RUST_ENV_KEEP_PREFIXES = ["RUSTUP_", "CARGO_NET_", "CARGO_HTTP_"];
const isRustEnv = (upper) => RUST_ENV_PREFIXES.some((prefix) => upper.startsWith(prefix));
const isKeptRustEnv = (upper) => RUST_ENV_KEEP.has(upper) || RUST_ENV_KEEP_PREFIXES.some((prefix) => upper.startsWith(prefix));

export function stripRustEnvironment(env, host = env) {
  const next = {};
  for (const [name, value] of Object.entries(env)) if (!isRustEnv(name.toUpperCase())) next[name] = value;
  for (const [name, value] of Object.entries(host)) {
    const upper = name.toUpperCase();
    if (isRustEnv(upper) && isKeptRustEnv(upper)) next[name] = value;
  }
  return next;
}

export function releaseSwitchInputs({ appRoot, config, target, prepare = [], nativeIos = false }) {
  if (!nativeIos) return { cargoManifest: target?.cargoManifest, commands: [], cargoCommands: [], problems: [] };
  const cargoManifest = target?.cargoManifest ?? declaredCargoManifest(config);
  const commands = prepare.map((command, index) => ({ label: `iosPackage.prepare[${index}]`, command }));
  const cargoCommands = prepare.filter((command) => command?.cmd === "cargo");
  return { cargoManifest, commands, cargoCommands, problems: nativeIosPrepareProblems({ appRoot, config, prepare }) };
}

export function iosPrepareExecutables(iosSpec) {
  return [...new Set((iosSpec?.prepare ?? []).map((command) => command?.cmd).filter((cmd) => typeof cmd === "string" && cmd && !/[\\/]/.test(cmd)))];
}

export function resolveIosBuildContext({ appRoot, config, target, iosSpec, exec, assertExecutables, exists = existsSync }) {
  if (!isNativeIosTarget({ appRoot, target })) return null;
  const hasPackageJson = exists(path.join(appRoot, "package.json"));
  const packageManager = hasPackageJson ? config.packageManager ?? "pnpm" : null;
  const rust = Boolean(declaredCargoManifest(config));
  assertExecutables(["xcodebuild", ...(iosSpec.projectSpec ? ["xcodegen"] : []), ...(packageManager ? [packageManager] : []), ...(rust ? ["cargo", "rustc"] : [])]);
  const toolVersions = collectIosNativeToolVersions({ packageManager, exec, projectSpec: iosSpec.projectSpec, rust });
  return { nativeIos: true, nativeLayout: null, hasPackageJson, toolVersions, prepareExecutables: iosPrepareExecutables(iosSpec) };
}

const oneLine = (text) => String(text ?? "").trim().split(/\r?\n/).map((line) => line.trim()).filter(Boolean).join(" ");

export function collectIosXcodeToolVersions({ exec, projectSpec }) {
  const xcodebuild = oneLine(exec("xcodebuild", ["-version"]));
  if (!xcodebuild) throw new Error("xcodebuild -version printed nothing");
  const xcodegen = projectSpec ? oneLine(exec("xcodegen", ["--version"])) : null;
  if (projectSpec && !xcodegen) throw new Error("xcodegen --version printed nothing");
  return { xcodebuild, xcodegen };
}

export function collectIosNativeToolVersions({ packageManager, exec, projectSpec, rust = false, nodeVersion = process.version }) {
  return {
    node: nodeVersion,
    packageManager: packageManager ? `${packageManager} ${exec(packageManager, ["--version"]).trim()}` : null,
    ...collectIosXcodeToolVersions({ exec, projectSpec }),
    cargo: rust ? oneLine(exec("cargo", ["-V"])) : null,
    rustc: rust ? oneLine(exec("rustc", ["-V"])) : null,
    rustHost: null,
    sccache: null,
  };
}

export function iosArchitecture({ hostArch = process.arch } = {}) {
  return hostArch === "arm64" ? "arm64" : "x64";
}

export function planIosNativeBuild({ vaultRoot, appRoot, platform = "ios", toolVersions, profile = "release", hostArch, hostEnv = process.env }) {
  if (!toolVersions?.xcodebuild) throw new Error("iOS build identity requires the xcodebuild version");
  const architecture = iosArchitecture({ hostArch });
  const payload = { projectType: "ios-native", xcodebuild: toolVersions.xcodebuild, xcodegen: toolVersions.xcodegen ?? null, architecture, profile };
  return planNativeBuild({ vaultRoot, appRoot, platform, payload, hostEnv });
}

// Native packaging without a Cargo target. The toolchain owns its compiler cache.
export function planNativeBuild({ vaultRoot, appRoot, platform, payload, hostEnv = process.env }) {
  const { architecture } = payload;
  const identity = { ...payload, target: architecture, features: [], fingerprint: createHash("sha256").update(JSON.stringify(payload)).digest("hex").slice(0, 16) };
  const buildDir = path.resolve(vaultRoot, "cache", payload.projectType, platform, identity.fingerprint);
  return {
    identity, architecture, buildDir,
    cacheMode: "legacy",
    managedCargoTarget: null,
    targetBridge: { run: (fn) => fn(), ensure() {} },
    sanitizeEnv: (env) => stripRustEnvironment(env, hostEnv),
    watchDirs: [buildDir, path.join(appRoot, ".cache")],
  };
}
