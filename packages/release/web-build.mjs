#!/usr/bin/env node
import path from "node:path";
import { pathToFileURL } from "node:url";
import fs from "node:fs";
import { spawnSync } from "./background-process.mjs";
import { existsSync, readFileSync } from "node:fs";
import { CommandSpecError, loadAppConfig, resolveInvocation, validateStep } from "./command-spec.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";
import { requireDoorRun } from "./gate-stages.mjs";
import { doorContextFor } from "./source-split.mjs";

export function parseWebBuildArgs(argv) {
  const opts = { config: defaultReleaseConfigFile(), dryRun: false };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--config") {
      const value = argv[i + 1];
      if (!value || value.startsWith("--")) throw new Error("--config needs a value");
      opts.config = value;
      i += 1;
    } else if (arg === "--dry-run") opts.dryRun = true;
    else throw new Error(`unknown web-build argument: ${arg}`);
  }
  return opts;
}

export function planWebBuild(config) {
  const steps = config?.web?.build;
  if (!Array.isArray(steps) || steps.length === 0) throw new CommandSpecError("the config declares no web.build steps");
  const unknown = Object.keys(config.web).filter((key) => key !== "build");
  if (unknown.length) throw new CommandSpecError(`web has unknown key(s): ${unknown.join(", ")} (allowed: build)`);
  return steps.map((step, index) => validateStep(step, `web.build[${index}]`));
}

export function webBuildDoorRefusal({ appRoot, env = process.env, spawnSyncFn = spawnSync, requireDoor = requireDoorRun }) {
  let context;
  try { context = doorContextFor({ cwd: appRoot, env, run: spawnSyncFn }); } catch (error) { return `right-release web-build: ${error.code ?? "RK_SOURCE_SPLIT"}: ${error.message}`; }
  if (!context) return "right-release web-build runs only inside a git repository, under a door run";
  return requireDoor({ env, commonDir: context.commonDir, commit: context.commit, command: "right-release web-build" });
}

export function typecheckOnlyTsc(invocation, { readFile = (f) => readFileSync(f, "utf8") } = {}) {
  const script = String(invocation.args?.find((a) => /(^|[\\/])typescript[\\/]bin[\\/]tsc$/.test(String(a))) ?? "");
  if (!script) return false;
  const args = invocation.args.slice(invocation.args.indexOf(script) + 1).map(String);
  if (args.includes("--noEmit")) return true;
  if (args.some((a) => a === "--build" || a === "-b")) return false;
  const p = args.indexOf("-p") >= 0 ? args.indexOf("-p") : args.indexOf("--project");
  let file = p >= 0 ? args[p + 1] : "tsconfig.json";
  if (!file) return false;
  file = path.resolve(invocation.cwd ?? ".", file);
  if (!/\.json$/i.test(file)) file = path.join(file, "tsconfig.json");
  try {
    const text = readFile(file).replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:"])\/\/.*$/gm, "$1").replace(/,(\s*[}\]])/g, "$1");
    return JSON.parse(text)?.compilerOptions?.noEmit === true;
  } catch { return false; }
}

export const directWebLaunch = (cmd, args) => ({ command: cmd, args });

function doorError(refusal) { const error = new Error(refusal); error.code = "RK_DOOR"; return error; }

export function runWebBuild(steps, { appRoot, env = process.env, dryRun = false, spawnSyncFn = spawnSync, requireDoor = requireDoorRun, log = console.log, door = directWebLaunch, readFile } = {}) {
  const refusal = webBuildDoorRefusal({ appRoot, env, spawnSyncFn, requireDoor });
  if (refusal) throw doorError(refusal);
  for (const step of steps) {
    const invocation = resolveInvocation(step, { appRoot, baseEnv: env });
    if (typecheckOnlyTsc(invocation, readFile ? { readFile } : {})) { log(`skipped (type-check only; Class A ran tsc for this commit): ${[invocation.cmd, ...invocation.args].join(" ")}`); continue; }
    log(`${dryRun ? "[dry-run] " : ""}${[invocation.cmd, ...invocation.args].join(" ")}`);
    if (dryRun) continue;
    const target = door(invocation.cmd, invocation.args, { env: invocation.env, stepEnv: step.env, cwd: invocation.cwd, exists: existsSync });
    const result = spawnSyncFn(target.command, target.args, { cwd: invocation.cwd, env: target.env ? { ...invocation.env, ...target.env } : invocation.env, stdio: "inherit" });
    if (result.error) throw result.error;
    if (result.status !== 0) return result.status ?? 1;
  }
  return 0;
}

export async function main(argv = process.argv.slice(2), { env = process.env, requireDoor = requireDoorRun, spawnSyncFn = spawnSync, loadConfig = loadAppConfig, log = console.log } = {}) {
  const opts = parseWebBuildArgs(argv);
  const appRoot = path.dirname(path.resolve(opts.config));
  const refusal = webBuildDoorRefusal({ appRoot, env, spawnSyncFn, requireDoor });
  if (refusal) throw doorError(refusal);
  const real = (p) => { try { return fs.realpathSync(p); } catch { return path.resolve(p); } };
  if (env.RK_GATE_WEB_BUILT && real(env.RK_GATE_WEB_BUILT) === real(appRoot)) { log(`right-release web-build: skipped; the door already produced the declared web outputs of ${appRoot} for this run`); return 0; }
  const { config } = await loadConfig(opts.config);
  return runWebBuild(planWebBuild(config), { appRoot, env, dryRun: opts.dryRun, spawnSyncFn, requireDoor, log });
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  main().then((code) => { process.exitCode = code; }, (error) => {
    console.error(`right-release web-build: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    process.exitCode = 1;
  });
}
