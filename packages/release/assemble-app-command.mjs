#!/usr/bin/env node
import { spawnSync } from "./background-process.mjs";
import nodeFs, { existsSync, realpathSync } from "node:fs";
import { BUILD_LAUNCH_REFUSED, buildLaunch } from "./build-launch.mjs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { assembleMacBundle, assembleWindowsPayload, AssembledAppError, loadStageReceipt, resolveAssembly, resolveNestedApp, verifyMacBundle, verifyReleaseBinding, verifyWindowsPayload, writeReleaseBinding } from "./assembled-app.mjs";
import { buildOuterApp, outerProductPath, resolveAssemblyStorage } from "./install-assembled-app.mjs";
import { nodeHostTriple } from "./stage-sidecar-command.mjs";
import { resolveLaunch } from "./recipe-build.mjs";

const SIGN_WINDOWS = fileURLToPath(new URL("./sign-windows.mjs", import.meta.url));
const OWN_RIGHT_RELEASE = fileURLToPath(new URL("./cli/right-release.mjs", import.meta.url));
const refuse = (code, message) => { throw new AssembledAppError(code, message); };

export function parseAssembleArgs(argv) {
  const opts = { platform: undefined, profile: "release", build: false, verifyStaged: false, signed: false, package: false, config: undefined, out: undefined };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const value = () => { const next = argv[i + 1]; if (!next || next.startsWith("--")) throw new Error(`${arg} needs a value`); i += 1; return next; };
    if (arg === "--platform") opts.platform = value();
    else if (arg === "--profile") opts.profile = value();
    else if (arg === "--config") opts.config = value();
    else if (arg === "--out") opts.out = value();
    else if (arg === "--build") opts.build = true;
    else if (arg === "--verify-staged") opts.verifyStaged = true;
    else if (arg === "--signed") opts.signed = true;
    else if (arg === "--package") opts.package = true;
    else throw new Error(`unknown assemble-app argument: ${arg}`);
  }
  if (!["mac", "win"].includes(opts.platform)) throw new Error("assemble-app requires --platform mac|win");
  if (!["dev", "release"].includes(opts.profile)) throw new Error("--profile must be dev or release");
  if (opts.signed && !opts.verifyStaged) throw new Error("--signed only applies to --verify-staged");
  if (opts.package && opts.platform !== "win") throw new Error("--package applies to --platform win (the mac DMG is packaged by the existing dmg step)");
  if (Number(opts.verifyStaged) + Number(opts.package) > 1) throw new Error("--verify-staged and --package are separate steps");
  if (opts.profile === "dev" && !opts.out && !opts.verifyStaged && !opts.package) throw new Error("--profile dev needs --out <dir>: a dev payload never lands in the release staging folder");
  return opts;
}

const realPath = (file) => { try { return realpathSync.native(file); } catch { return path.resolve(file); } };
const sameRoot = (marker, dir, real) => typeof marker === "string" && marker !== "" && real(marker) === real(dir);
const withinRoot = (marker, dir, real) => {
  if (typeof marker !== "string" || marker === "") return false;
  const rel = path.relative(real(marker), real(dir));
  return rel === "" || (!rel.startsWith("..") && !path.isAbsolute(rel));
};

// The release subcommand a prepare row runs ("web-build", "stage-sidecar", ...) and its remaining args, or null.
function releaseSubcommand(command, args) {
  if (command.cmd === "right-release") return { name: args[0], rest: args.slice(1) };
  if (command.cmd !== "pnpm") return null;
  if (args[0] === "exec" && args[1] === "right-release") return { name: args[2], rest: args.slice(3) };
  if (args[0] === "right-release") return { name: args[1], rest: args.slice(2) };
  return null;
}
const optionValue = (args, name) => { const i = args.indexOf(name); return i < 0 ? undefined : args[i + 1]; };

// Gate-staged markers (rightkit-gate sets them through the child env only, never process.env):
//   RK_GATE_DEPS_INSTALLED   snapshot root whose pnpm dependencies the gate already installed
//   RK_GATE_WEB_BUILT        snapshot app root whose declared web outputs the gate already built
//   RK_GATE_SIDECARS_STAGED  snapshot app root whose sidecars the gate already staged
//   RK_GATE_SIDECARS_TARGET  concrete target triple those sidecars were staged for
// A step is skipped only when the marker realpath-equals this step's app root (install: the marker root
// contains the step's cwd, since one workspace install covers every app under it) and, for sidecars, the
// requested target resolves to the staged triple. Anything else runs as before.
export function gateStagedSkip({ command, args, cwd, env, real = realPath, hostTriple = nodeHostTriple }) {
  if (command.cmd === "pnpm") {
    // `pnpm --dir <app> install ...` (also -C, --prefix) installs in <app>: the root that must sit inside the gate's install is that one.
    let at = cwd;
    let rest = args;
    while (rest.length >= 2 && (rest[0] === "--dir" || rest[0] === "-C" || rest[0] === "--prefix")) { at = path.resolve(at, rest[1]); rest = rest.slice(2); }
    if (rest[0] === "install" || rest[0] === "i") return withinRoot(env.RK_GATE_DEPS_INSTALLED, at, real) ? "install" : null;
  }
  const sub = releaseSubcommand(command, args);
  if (!sub || (sub.name !== "web-build" && sub.name !== "stage-sidecar")) return null;
  const config = optionValue(sub.rest, "--config");
  const appRoot = config ? path.dirname(path.resolve(cwd, config)) : cwd;
  if (sub.name === "web-build") return sameRoot(env.RK_GATE_WEB_BUILT, appRoot, real) ? "web-build" : null;
  if (!sameRoot(env.RK_GATE_SIDECARS_STAGED, appRoot, real) || !env.RK_GATE_SIDECARS_TARGET) return null;
  const requested = optionValue(sub.rest, "--target");
  if (requested === "package") return null;
  let wanted;
  try { wanted = requested === undefined ? (env.TAURI_ENV_TARGET_TRIPLE || hostTriple()) : requested === "host" ? hostTriple() : requested; } catch { return null; }
  return wanted === env.RK_GATE_SIDECARS_TARGET ? "stage-sidecar" : null;
}

export function runPrepare({ root, spec, env, run, resolveCommand, log, door = buildLaunch, exists = existsSync, real = realPath, platform = process.platform, hostTriple = nodeHostTriple }) {
  for (const command of spec.prepare.release) {
    const args = (command.args ?? []).map(String);
    const cwd = path.resolve(root, command.cwd ?? ".");
    const skipped = gateStagedSkip({ command, args, cwd, env, real, hostTriple });
    if (skipped) { log(`assemble-app: prepare ${command.cmd} ${args.join(" ")} skipped; the gate already did ${skipped} for this snapshot root${skipped === "stage-sidecar" ? ` and target ${env.RK_GATE_SIDECARS_TARGET}` : ""}`); continue; }
    const ownReleaseStep = (args[0] === "exec" && args[1] === "right-release") || args[0] === "right-release";
    const resolved = command.cmd === "pnpm" && !ownReleaseStep ? { command: "pnpm", args } : resolveCommand(command.cmd, args, { root, env });
    const own = resolved.command === process.execPath && resolved.args[0] === OWN_RIGHT_RELEASE;
    let launch = resolved;
    if (!own) {
      try { launch = { ...resolved, ...door(command.cmd === "pnpm" ? "pnpm" : resolved.command, command.cmd === "pnpm" ? args : resolved.args, { env: resolved.env ?? env, stepEnv: command.env, cwd, exists }) }; }
      catch (error) { if (error?.code === BUILD_LAUNCH_REFUSED) refuse("ASSEMBLY_BUILD_REFUSED", `prepare command refused before it started: ${error.message}`); throw error; }
    }
    // Windows has no pnpm.exe on PATH, only pnpm.cmd and pnpm.ps1: a bare "pnpm" spawned without a shell is ENOENT (Prana
    // 0.6.114). It runs as pnpm itself does (npm_execpath), or through a shell that resolves pnpm.cmd.
    if (platform === "win32" && launch.command === "pnpm") launch = { ...launch, ...resolveLaunch({ cmd: "pnpm", args: launch.args, platform, env: launch.env ? { ...env, ...launch.env } : env }) };
    log(`assemble-app: prepare ${command.cmd} ${args.join(" ")}`);
    const baseEnv = launch.env && launch.env !== resolved.env ? { ...(resolved.env ?? env), ...launch.env } : (launch.env ?? env);
    const result = run(launch.command, launch.args, { cwd, env: { ...baseEnv, ...(command.env ?? {}) }, stdio: "inherit", windowsHide: true, shell: launch.shell === true, timeout: command.timeoutMs });
    if (result.error || result.status !== 0) refuse("ASSEMBLY_BUILD_FAILED", `prepare command failed (${result.status ?? result.error?.message}): ${command.cmd} ${args.join(" ")}`);
  }
}

const outputOf = ({ root, spec, opts }) => path.resolve(root, opts.out ?? spec.stagingOutput);

export function findMakensis({ env = process.env, fs = nodeFs, run = spawnSync } = {}) {
  const local = env.LOCALAPPDATA ?? "";
  const candidates = [env.RIGHTKIT_MAKENSIS, env.MAKENSIS, "C:\\Program Files (x86)\\NSIS\\makensis.exe", "C:\\Program Files\\NSIS\\makensis.exe", local && path.join(local, "tauri", "NSIS", "makensis.exe")];
  const found = candidates.find((candidate) => candidate && fs.existsSync(candidate));
  if (found) return found;
  const where = run("where", ["makensis"], { encoding: "utf8", windowsHide: true, shell: false });
  if (where.status === 0 && String(where.stdout ?? "").trim()) return String(where.stdout).split(/\r?\n/)[0].trim();
  return refuse("ASSEMBLY_TOOL_MISSING", "makensis (NSIS 3) was not found; install NSIS on the packaging host or set RIGHTKIT_MAKENSIS");
}

export function nsisArguments({ root, spec, payload, output, version }) {
  const subst = (text) => text.replaceAll("{payload}", payload).replaceAll("{output}", output).replaceAll("{version}", version);
  return ["/V2", ...Object.entries(spec.nsis.defines).map(([name, value]) => `/D${name}=${subst(value)}`), path.resolve(root, spec.nsis.script)];
}

export async function assembleApp({ root, config, opts, env = process.env, deps = {} }) {
  const d = { fs: nodeFs, run: spawnSync, log: (line) => console.log(line), storage: resolveAssemblyStorage, buildOuter: buildOuterApp, ...deps };
  if (!d.resolveCommand) ({ resolveCommand: d.resolveCommand } = await import("./command-resolve.mjs"));
  const spec = resolveAssembly(config, opts.platform);
  const out = outputOf({ root, spec, opts });
  const profile = opts.profile;

  if (opts.verifyStaged) {
    if (spec.platform === "mac") {
      if (profile === "release") verifyReleaseBinding({ root, spec, output: out, rehash: !opts.signed, fs: d.fs });
      verifyMacBundle({ root, spec, bundle: out, profile, signed: opts.signed, env, deps: { fs: d.fs, run: d.run } });
    } else {
      if (profile === "release") verifyReleaseBinding({ root, spec, output: out, rehash: false, fs: d.fs });
      verifyWindowsPayload({ spec, payload: out, profile, fs: d.fs });
    }
    d.log(`assemble-app: ${out} verified`);
    return { verified: out };
  }

  if (opts.package) {
    if (!spec.nsis) refuse("ASSEMBLY_CONFIG_INVALID", "assembly.win.nsis is not declared");
    verifyReleaseBinding({ root, spec, output: out, rehash: false, fs: d.fs });
    verifyWindowsPayload({ spec, payload: out, profile: "release", fs: d.fs });
    const output = path.resolve(root, spec.nsis.output);
    d.fs.mkdirSync(path.dirname(output), { recursive: true });
    d.fs.rmSync(output, { force: true });
    const makensis = (d.findMakensis ?? findMakensis)({ env, fs: d.fs, run: d.run });
    const made = d.run(makensis, nsisArguments({ root, spec, payload: out, output, version: String(config.version ?? "") }), { cwd: root, env, stdio: "inherit", windowsHide: true, shell: false });
    if (made.error || made.status !== 0) refuse("ASSEMBLY_BUILD_FAILED", `makensis failed (${made.status ?? made.error?.message})`);
    if (!d.fs.existsSync(output)) refuse("ASSEMBLY_BUILD_FAILED", `makensis did not write ${output}`);
    const signed = d.run(process.execPath, [SIGN_WINDOWS, output], { cwd: root, env, stdio: "inherit", windowsHide: true, shell: false });
    if (signed.error || signed.status !== 0) refuse("ASSEMBLY_SIGNING_FAILED", `sign-windows failed on ${output} (${signed.status ?? signed.error?.message})`);
    d.log(`assemble-app: installer ${output}`);
    return { installer: output };
  }

  if (opts.build) runPrepare({ root, spec, env, run: d.run, resolveCommand: d.resolveCommand, log: d.log, ...(d.door ? { door: d.door } : {}), ...(d.exists ? { exists: d.exists } : {}) });
  const receipt = loadStageReceipt({ root, spec, profile, fs: d.fs });
  if (spec.platform === "mac") {
    const storage = d.storage({ root, profile, env, run: d.run });
    if (opts.build) d.buildOuter({ root, spec, storage, profile, env, run: d.run });
    const outerApp = outerProductPath({ spec, storage });
    const nestedApps = spec.nested.map((entry) => resolveNestedApp({ root, entry, spec, profile, deps: { fs: d.fs, ...(d.resolveTargetRoot ? { resolveTargetRoot: d.resolveTargetRoot } : {}) } }));
    const { bound } = assembleMacBundle({ root, spec, profile, out, outerApp, nestedApps, receipt, env, deps: { fs: d.fs, run: d.run, log: d.log, ...(d.commitCount ? { commitCount: d.commitCount } : {}) } });
    if (profile === "release") {
      writeReleaseBinding({ root, spec, bound, fs: d.fs });
      verifyReleaseBinding({ root, spec, output: out, rehash: true, fs: d.fs });
    }
    verifyMacBundle({ root, spec, bundle: out, profile, signed: false, env, deps: { fs: d.fs, run: d.run } });
  } else {
    const { bound } = assembleWindowsPayload({ root, spec, profile, out, receipt, deps: { fs: d.fs, log: d.log } });
    if (profile === "release") {
      writeReleaseBinding({ root, spec, bound, fs: d.fs });
      verifyReleaseBinding({ root, spec, output: out, rehash: true, fs: d.fs });
    }
    verifyWindowsPayload({ spec, payload: out, profile, fs: d.fs });
  }
  d.log(`assemble-app: ${profile} ${spec.platform} output ${out}`);
  return { output: out };
}

export async function main(argv = process.argv.slice(2)) {
  const opts = parseAssembleArgs(argv);
  const { defaultReleaseConfigFile, importReleaseConfig } = await import("./release-config.mjs");
  const configPath = path.resolve(opts.config ?? defaultReleaseConfigFile());
  const config = await importReleaseConfig(configPath, { lenient: true });
  return assembleApp({ root: path.dirname(configPath), config, opts, env: process.env });
}

const realOrSelf = (file) => { try { return realpathSync(file); } catch { return path.resolve(file); } };
if (process.argv[1] && realOrSelf(process.argv[1]) === realOrSelf(fileURLToPath(import.meta.url))) {
  main().catch((error) => { console.error(`right-release assemble-app: ${error.code ? `[${error.code}] ` : ""}${error.message}`); process.exitCode = 1; });
}
