import { existsSync, readFileSync, realpathSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { resolveExecutor } from "./gate-executor.mjs";
import { gateNoBroker } from "./managed-cargo.mjs";
import { resolveExecutable } from "./admission-host.mjs";
import { CARRIED_CARGO_MAP_ENV as CARRIED_MAP_ENV, carriedCargoMapOf, runStageAdapter } from "./stage-seam.mjs";
import { spawnSync } from "./background-process.mjs";
import { managedRuntimeClient } from "./managed-roots.mjs";
import { QA_HANDOFF_ENV, adapterEnvLaunch } from "./adapter-env.mjs";
import { cargoCommandIndex, expandCargoAliases } from "./cargo-target-shim.mjs";
import { swiftScratchRefusal } from "./swift-scratch.mjs";
import { NATIVE_ADAPTERS, NATIVE_SIGNING_FILE_ENV, nativeManagedOutputs, nativeOutputsFromReceipt, nativeSigningFileRefusal, nativeStateDir, nativeToolLaunch, nativeToolOf } from "./native-adapters.mjs";

const SNAPSHOT_STAGE_ENV = "RK_GATE_CHECKOUT";

export const BUILD_LAUNCH_REFUSED = "RK_BUILD_LAUNCH_REFUSED";
const QA_STEP_REMOVED = "a build or test step runs no QA (GATE-CONTRACT GC-A07): QA journeys run after the build against the installed dev copy, started by `right-release qa --stage installed`";
const OWN_RIGHT_RELEASE = fileURLToPath(new URL("./cli/right-release.mjs", import.meta.url));
const RECIPE_BUILD_HELPER = fileURLToPath(new URL("./recipe-build.mjs", import.meta.url));
const CREATE_MAC_UPDATER_HELPER = fileURLToPath(new URL("./create-mac-updater.mjs", import.meta.url));
export const INTERNAL_RELEASE_HELPERS = Object.freeze([OWN_RIGHT_RELEASE, RECIPE_BUILD_HELPER, CREATE_MAC_UPDATER_HELPER]);
const CARRIED_RUN = fileURLToPath(new URL("./carried-cargo-run.mjs", import.meta.url));
const CARRIED_ADAPTER_RUN = fileURLToPath(new URL("./carried-adapter-run.mjs", import.meta.url));
const PNPM_VALUE_OPTIONS = new Set(["--dir", "-C", "--filter", "-F", "--prefix", "--config", "--reporter", "--workspace-concurrency"]);
const NODE_FLAGS = /^--(?:disable-warning=[A-Za-z0-9_-]+|no-experimental-webstorage|no-warnings|enable-source-maps|max-old-space-size=\d+|stack-size=\d+)$/;
export const EXEC_TARGETS = Object.freeze(["tauri"]);
const ADAPTER_PROGRAMS = Object.freeze({ "rightkit-pnpm": "pnpm", "rightkit-node": "node", "rightkit-swift": "swift", "rightkit-xcodegen": "xcodegen", "rightkit-xcodebuild": "xcodebuild", "rightkit-gradle": "gradle", "rightkit-cmake": "cmake" });
const name = (program) => path.basename(String(program ?? "").replaceAll("\\", "/")).replace(/\.(exe|cmd|bat)$/i, "").toLowerCase();

function refuse(message, reason) {
  const error = new Error(message);
  error.code = BUILD_LAUNCH_REFUSED;
  if (reason !== undefined) error.reason = reason;
  throw error;
}

export function cargoNdkOutputProblem(words) {
  const sub = words.find((word) => !word.startsWith("-"));
  if (sub !== "ndk") return null;
  for (let i = 0; i < words.length; i += 1) {
    const word = words[i];
    const value = word === "-o" || word === "--output-dir" ? words[i + 1] : word.startsWith("--output-dir=") ? word.slice("--output-dir=".length) : undefined;
    if (value === undefined) continue;
    if (value === "") return "-o is empty, not a directory of the workspace";
    const parts = value.split(/[\\/]/).filter((part) => part !== "" && part !== ".");
    if (parts.length === 0) return `-o ${value} is the working directory itself, not a directory in it`;
    if (parts.some((part) => part.toLowerCase() === ".git")) return `-o ${value} is inside .git`;
  }
  return null;
}

function pnpmCommandAt(words) {
  for (let i = 0; i < words.length; i += 1) {
    const w = words[i];
    if (w === "--") return -1;
    if (w.startsWith("-")) { if (PNPM_VALUE_OPTIONS.has(w)) i += 1; continue; }
    return i;
  }
  return -1;
}

export function pnpmCommandOf(args) {
  const words = args.map(String);
  const at = pnpmCommandAt(words);
  return at < 0 ? null : words[at];
}

export const onSnapshotRoute = (env) => Boolean(env?.[CARRIED_MAP_ENV] || env?.[SNAPSHOT_STAGE_ENV]);

export function snapshotInstallSkip(command, args, env) {
  if (name(command) !== "pnpm" || !onSnapshotRoute(env)) return null;
  const sub = pnpmCommandOf(args);
  return sub === "install" || sub === "i" ? `pnpm ${args.join(" ")}: the gate already installed this snapshot's dependencies` : null;
}

export function buildLaunch(command, args = [], host = {}) {
  if (name(command) === "rightkit-qa") refuse(`rightkit-qa ${args.join(" ")}: ${QA_STEP_REMOVED}`);
  const env = host.env ?? process.env;
  const platform = host.platform ?? process.platform;
  const exists = host.exists;
  const lookup = (cmd) => { const found = resolveExecutable(cmd, { env, hostPlatform: platform, exists: exists ?? (() => false) }); return found ? [found] : []; };
  if (snapshotInstallSkip(command, args, env)) return { command: process.execPath, args: [CARRIED_ADAPTER_RUN, "--skip-install", ...args.map(String)] };
  const executor = resolveExecutor({ env, platform, exists, which: host.which ?? lookup, readFile: host.readFile ?? ((file) => readFileSync(file, "utf8")), forceDirect: gateNoBroker(env) });
  if (executor.kind === "refuse") refuse(`${name(command)} ${args.join(" ")}: ${executor.problem}`);
  if (executor.kind === "direct") {
    const signingEnv = host.signingFile && nativeToolOf(command) !== null ? { [NATIVE_SIGNING_FILE_ENV]: String(host.signingFile) } : null;
    const extra = executor.env || signingEnv ? { env: { ...(executor.env ?? {}), ...(signingEnv ?? {}) } } : {};
    if (name(command) === "rustright") {
      if (!["cargo", "rustc", "rustdoc"].includes(String(args[0]))) refuse(`rustright ${args.join(" ")}: no broker on this ${platform} host, and only rustright cargo|rustc|rustdoc map to the toolchain`);
      return { command: String(args[0]), args: args.slice(1).map(String), ...extra };
    }
    return { command, args, ...extra };
  }
  const program = name(command);
  const handoffEnv = () => {
    const found = {};
    for (const key of QA_HANDOFF_ENV) if (typeof env[key] === "string" && env[key] !== "") found[key] = env[key];
    return found;
  };
  const cargoHandoffEnv = (cargoArgs) => {
    const present = Object.keys(handoffEnv());
    const cargoWords = expandCargoAliases(cargoArgs.map(String));
    const cargoAt = cargoCommandIndex(cargoWords);
    if (!present.length || cargoAt === null || !["test", "bench", "run", "nextest"].includes(cargoWords[cargoAt])) return {};
    for (const key of present) {
      if (!(path.isAbsolute(env[key]) || path.win32.isAbsolute(env[key])) || env[key].split(/[\\/]/).includes("..")) refuse(`${name(command)} ${args.join(" ")}: ${key} must be an absolute path with no '..' (the signed artifact's exact path); it is not forwarded`);
    }
    const existing = String(env.RUSTRIGHT_FORWARD_ENV ?? "").split(",").map((n) => n.trim()).filter(Boolean);
    return { env: { RUSTRIGHT_FORWARD_ENV: [...new Set([...existing, ...present])].join(",") } };
  };
  const carriedArgs = program === "cargo" ? args : program === "rustright" && String(args[0]) === "cargo" ? args.slice(1) : null;
  const ndkProblem = carriedArgs ? cargoNdkOutputProblem(carriedArgs.map(String)) : null;
  if (ndkProblem) refuse(`RK_NDK_OUTPUT_DENIED: cargo ${carriedArgs.join(" ")}: ${ndkProblem}; the broker's cargo-ndk output check would refuse it, so it is not sent`, "RK_NDK_OUTPUT_DENIED");
  const carried = carriedArgs ? carriedCargoMapOf(env) : null;
  if (carried?.error) refuse(`${name(command)} ${args.join(" ")}: ${carried.error}; a snapshot stage's Cargo step is never sent to the client around its carrier`);
  if (carriedArgs && carried?.map) return { command: process.execPath, args: [CARRIED_RUN, ...carriedArgs.map(String)], ...cargoHandoffEnv(carriedArgs) };
  const client = () => lookup("rustright")[0] ?? refuse(`rustright is not on PATH: on a broker-managed host ${program} runs only as a broker job`);
  const adapterMap = ["pnpm", "node", "swift"].includes(program) || nativeToolOf(command) !== null ? carriedCargoMapOf(env) : null;
  if (adapterMap?.error) refuse(`${name(command)} ${args.join(" ")}: ${adapterMap.error}; a snapshot stage's step is never sent to the client around its carrier`);
  const stepEnvLaunch = () => {
    try {
      return adapterEnvLaunch({ ...(host.stepEnv ?? {}), ...handoffEnv() });
    } catch (error) {
      const refusal = new Error(`${name(command)} ${args.join(" ")}: ${error.message}`);
      refusal.code = BUILD_LAUNCH_REFUSED;
      refusal.reason = error.code;
      throw refusal;
    }
  };
  const executorClient = () => executor.client ?? managedRuntimeClient(env, platform, exists) ?? refuse(`${name(command)} ${args.join(" ")}: no installed RustRight client for this broker-managed ${platform} host (the declared Linux broker client, or the managed runtime client); a native build tool is never launched through a PATH lookup`, "RK_NATIVE_CLIENT_UNRESOLVED");
  const adapterLaunch = (adapter, adapterArgs, resolveClient = client) => {
    const stepLaunchEnv = stepEnvLaunch();
    const launchEnv = { ...(Object.keys(stepLaunchEnv).length ? { env: stepLaunchEnv } : {}), ...(stepLaunchEnv.signingEnvDropped?.length ? { signingEnvDropped: stepLaunchEnv.signingEnvDropped } : {}) };
    return adapterMap?.map ? { command: process.execPath, args: [CARRIED_ADAPTER_RUN, adapter, "--", ...adapterArgs], ...launchEnv } : { command: resolveClient(), args: ["run", adapter, "--", ...adapterArgs], ...launchEnv };
  };
  if (program === "cargo") return { command: client(), args: ["cargo", ...args.map(String)], ...cargoHandoffEnv(args) };
  if (program === "rustright") {
    const snapshotMap = carriedCargoMapOf(env);
    if (!snapshotMap) {
      if (args[0] === "run" && String(args[1]) === "rightkit-qa") refuse(`rustright ${args.join(" ")}: ${QA_STEP_REMOVED}`);
      return { command: client(), args: args.map(String) };
    }
    if (snapshotMap.error) refuse(`rustright ${args.join(" ")}: ${snapshotMap.error}; a snapshot stage's step is never sent to the client around its carrier`);
    const adapterProgram = args[0] === "run" && args[2] === "--" ? ADAPTER_PROGRAMS[String(args[1])] : undefined;
    if (!adapterProgram) refuse(`rustright ${args.join(" ")}: a snapshot stage carries every compile, and this client call maps to no registered adapter (rustright run rightkit-pnpm|rightkit-node|rightkit-swift -- <args>); it is never sent to the client uncarried`);
    return buildLaunch(adapterProgram, args.slice(3), host);
  }
  const nativeTool = nativeToolOf(command);
  if (nativeTool !== null) {
    const entry = NATIVE_ADAPTERS[nativeTool];
    const cwd = host.cwd ?? process.cwd();
    const launch = nativeToolLaunch(nativeTool, args, { cwd });
    if (launch.refusal) refuse(`${launch.refusal.code}: ${launch.refusal.message}`, launch.refusal.code);
    const signing = nativeSigningFileRefusal(nativeTool, host.signingFile, { signerRoot: host.signerRoot });
    if (signing) refuse(`${signing.code}: ${signing.message}`, signing.code);
    const launchedBare = adapterLaunch(entry.adapter, launch.args, executorClient);
    const launched = !adapterMap?.map && executor.env ? { ...launchedBare, env: { ...(launchedBare.env ?? {}), ...executor.env } } : launchedBare;
    const snapshotRoot = adapterMap?.map?.broker?.snapshot?.path;
    const real = (dir) => { try { return realpathSync(dir); } catch { return path.resolve(dir); } };
    const relativeCwd = typeof snapshotRoot === "string" && snapshotRoot ? path.relative(real(snapshotRoot), real(cwd)).split(path.sep).join("/") : null;
    return { ...launched, native: { tool: nativeTool, adapter: entry.adapter, args: launch.args, relativeCwd, carried: Boolean(adapterMap?.map) } };
  }
  if (program === "swift") {
    const owned = swiftScratchRefusal(args.map(String));
    if (owned) refuse(`${owned.code}: ${owned.message}`);
    return adapterLaunch("rightkit-swift", args.map(String));
  }
  if (command === process.execPath && INTERNAL_RELEASE_HELPERS.includes(path.resolve(String(args[0] ?? "")))) {
    const options = String(env.NODE_OPTIONS ?? "");
    if (options.trim() !== "" && options !== String(process.env.NODE_OPTIONS ?? "")) refuse(`right-release ${args.slice(1).join(" ")}: NODE_OPTIONS is neither empty nor exactly this process's own; on a broker-managed host the door's own right-release runs with no added startup code (rightkit#1241)`);
    return { command, args };
  }
  if (program === "node") {
    const at = args.findIndex((a) => !String(a).startsWith("-"));
    const flags = (at < 0 ? args : args.slice(0, at)).map(String);
    const bad = flags.find((f) => !NODE_FLAGS.test(f));
    if (at < 0 || bad !== undefined) refuse(`node ${args.join(" ")}: ${bad !== undefined ? `node flag ${bad} is not allowed` : "no script"}; on a broker-managed host node runs only a workspace script as a broker job (rightkit-node, rightkit#1241)`);
    const cwd = host.cwd ?? process.cwd();
    const script = path.isAbsolute(String(args[at])) ? path.relative(cwd, String(args[at])) : String(args[at]);
    if (!script || script.startsWith("..") || path.isAbsolute(script)) refuse(`node ${args[0]}: the script is outside the job's workspace (${cwd}); on a broker-managed host node runs only workspace scripts as broker jobs (rightkit-node, rightkit#1241)`);
    return adapterLaunch("rightkit-node", [...flags, script.replaceAll("\\", "/"), ...args.slice(at + 1).map(String)]);
  }
  if (program === "pnpm") {
    const words = args.map(String);
    if (words[0] === "exec" && words[1] === "right-release") {
      const options = String(env.NODE_OPTIONS ?? "");
      if (options.trim() !== "" && options !== String(process.env.NODE_OPTIONS ?? "")) refuse(`pnpm ${words.join(" ")}: NODE_OPTIONS is neither empty nor exactly this process's own; on a broker-managed host the door runs right-release only with no added startup code`);
      return { command: process.execPath, args: [OWN_RIGHT_RELEASE, ...words.slice(2)] };
    }
    const execAt = pnpmCommandAt(words);
    if (execAt >= 0 && words[execAt] === "exec" && !EXEC_TARGETS.includes(words[execAt + 1] ?? "")) refuse(`pnpm ${words.join(" ")}: pnpm exec target ${JSON.stringify(words[execAt + 1] ?? null)} is not allowed (allowed: ${EXEC_TARGETS.join(", ")}); on a broker-managed host pnpm exec runs only those, as a broker job (rightkit#1241)`);
    return adapterLaunch("rightkit-pnpm", words);
  }
  return refuse(`${program} ${args.join(" ")}: no broker adapter runs this command yet, and on a broker-managed host a build or test command never runs around the broker (rightkit#1241)`);
}

// A host without a broker: the runner names where xcodebuild writes, inside its own state folder, so the result can say where.
const DIRECT_XCODE_FLAGS = Object.freeze({ "derived-data": "-derivedDataPath", archive: "-archivePath", export: "-exportPath", "result-bundle": "-resultBundlePath" });
function directXcodeOutputs(args, state) {
  // xcodebuild refuses -derivedDataPath without a scheme, so other calls run as sent. A path the caller named stays the caller's.
  if (!args.includes("-scheme") && !args.includes("-exportArchive")) return [];
  return nativeManagedOutputs("xcodebuild", args, { state, jobId: "direct" }).outputs.filter(({ role }) => !args.includes(DIRECT_XCODE_FLAGS[role]));
}

export function createNativeRunner({ cwd = process.cwd(), env = process.env, platform = process.platform, exists = existsSync, which, readFile, signerRoot } = {}) {
  const hostOf = (options) => ({
    env: options.env ?? env, platform, exists, cwd: options.cwd ?? cwd,
    ...(which ? { which } : {}), ...(readFile ? { readFile } : {}),
    ...(options.signingFile ? { signingFile: options.signingFile } : {}), ...((options.signerRoot ?? signerRoot) ? { signerRoot: options.signerRoot ?? signerRoot } : {}),
  });
  const plan = (command, args = [], options = {}) => {
    if (nativeToolOf(command) === null) refuse(`RK_NATIVE_TOOL_REFUSED: ${name(command)} ${args.join(" ")}: not a native build tool (xcodegen, xcodebuild, gradle, cmake); a compiler-capable phase has no generic spawn (rightkit#1241), and a non-compiling command is the caller's own direct step`, "RK_NATIVE_TOOL_REFUSED");
    return buildLaunch(command, args.map(String), hostOf(options));
  };
  const refused = (error, tool) => ({
    ok: false, status: null, signal: null, stdout: "", stderr: `${error.message}\n`, error, refusal: { code: error.reason ?? error.code, message: error.message },
    tool: tool ?? null, adapter: tool ? NATIVE_ADAPTERS[tool].adapter : null, argv: null, carried: false, relativeCwd: null, requestId: null, outputDir: null, outputs: null, nestedChildren: null,
  });
  const run = (command, args = [], options = {}) => {
    const tool = nativeToolOf(command);
    let launch;
    try { launch = plan(command, args, options); } catch (error) { if (error?.code === BUILD_LAUNCH_REFUSED) return refused(error, tool); throw error; }
    let directOutputs = null;
    if (!launch.native) {
      // One folder for every step of this runner: an export reads the archive the step before it wrote.
      const state = nativeStateDir(path.resolve(cwd, ".right-release", "native"), tool, "");
      const owned = tool === "xcodebuild" ? directXcodeOutputs(launch.args, state) : [];
      // What an earlier run left must not pass for this one's. An export's archive is its input and stays.
      const fresh = launch.args.includes("-exportArchive") ? ["export"] : ["archive", "result-bundle"];
      for (const { role, path: file } of owned) if (fresh.includes(role)) rmSync(file, { recursive: true, force: true });
      const directArgs = [...launch.args, ...owned.flatMap(({ role, path: file }) => [DIRECT_XCODE_FLAGS[role], file])];
      launch = { ...launch, args: directArgs, native: { tool, adapter: null, args: directArgs, relativeCwd: null, carried: false } };
      if (owned.length) directOutputs = { ok: true, source: "direct", state, outputs: owned, byRole: Object.fromEntries(owned.map(({ role, path: file }) => [role, file])) };
    }
    const { native } = launch;
    const runEnv = { ...(options.env ?? env), ...(launch.env ?? {}) };
    const stepCwd = options.cwd ?? cwd;
    let result;
    if (native.carried) {
      const carried = carriedCargoMapOf(runEnv);
      if (!carried?.map) return refused(Object.assign(new Error(`${name(command)}: ${carried?.error ?? "no carried map in the environment"}; a snapshot stage's native step is never sent to the client around its carrier`), { code: BUILD_LAUNCH_REFUSED, reason: "RK_ADAPTER_CARRIER_MISSING" }), tool);
      result = runStageAdapter(native.adapter, native.args, { cwd: stepCwd, env: runEnv, stdio: options.stdio === "inherit" ? "inherit" : "capture" }, { map: carried.map });
    } else {
      result = spawnSync(launch.command, launch.args, { cwd: stepCwd, env: runEnv, encoding: "utf8", windowsHide: true, shell: false, maxBuffer: 512 * 1024 * 1024, ...(options.stdio ? { stdio: options.stdio } : {}), ...(options.timeout ? { timeout: options.timeout } : {}) });
    }
    const outputDir = typeof result.outputDir === "string" ? result.outputDir : null;
    const requestId = typeof result.requestId === "string" ? result.requestId : null;
    let outputs = result.status === 0 ? directOutputs : null;
    if (outputDir !== null && result.status === 0) {
      const mapped = { tool: native.tool, args: native.args, outputDir, relativeCwd: native.relativeCwd ?? "", jobId: requestId ?? undefined };
      const managed = result.executable?.managedOutputs;
      if (managed !== undefined) outputs = { ...nativeOutputsFromReceipt(managed, mapped), source: "receipt" };
      else {
        const state = nativeStateDir(outputDir, native.tool, native.relativeCwd ?? "");
        const grammar = nativeManagedOutputs(native.tool, native.args, { state, jobId: requestId ?? undefined });
        const unresolved = grammar.outputs.filter((entry) => entry.unresolved).map((entry) => entry.role);
        const resolved = grammar.outputs.filter((entry) => !entry.unresolved).map(({ role, path: file }) => ({ role, path: file }));
        outputs = { ok: true, source: "grammar", state, outputs: resolved, byRole: Object.fromEntries(resolved.map(({ role, path: file }) => [role, file])), ...(unresolved.length ? { unresolved } : {}) };
      }
    }
    const error = result.error ?? (result.refusal ? Object.assign(new Error(result.refusal.message), { code: result.refusal.code }) : null);
    return {
      ok: result.status === 0 && !error && !result.refusal, status: result.status ?? null, signal: result.signal ?? null, stdout: String(result.stdout ?? ""), stderr: String(result.stderr ?? ""), error,
      refusal: result.refusal ? { code: result.refusal.code, message: result.refusal.message } : null,
      tool: native.tool, adapter: native.adapter, argv: [...native.args], carried: native.carried, relativeCwd: native.relativeCwd,
      requestId, outputDir, outputs, nestedChildren: Array.isArray(result.nestedChildren) ? result.nestedChildren : null,
    };
  };
  return Object.freeze({ plan, run });
}
