#!/usr/bin/env node
import { invokedDirectly } from "./invoked-directly.mjs";
import path from "node:path";
import { pathToFileURL } from "node:url";
import fs from "node:fs";
import { spawnSync } from "./background-process.mjs";
import { existsSync } from "node:fs";
import { CommandSpecError, loadAppConfig, resolveInvocation, validateStep } from "./command-spec.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";
import { doorRefusal } from "./door.mjs";
import { resolveCommand } from "./command-resolve.mjs";
import { assertNoWebBundleMocks, frontendBundleDirs } from "./qa-control-scan.mjs";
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

export function webBuildDoorRefusal({ appRoot, env = process.env, spawnSyncFn = spawnSync, requireDoor = doorRefusal }) {
  return requireDoor({ cwd: appRoot, env, run: spawnSyncFn, command: "right-release web-build", stage: "check" });
}

export const directWebLaunch = (cmd, args, { env = process.env, cwd, platform = process.platform } = {}) =>
  platform === "win32" && cmd === "pnpm" ? resolveCommand(cmd, args, { root: cwd, env, platform }) : { command: cmd, args };

function doorError(refusal) { const error = new Error(refusal); error.code = "RK_DOOR"; return error; }

export function runWebBuild(steps, { appRoot, env = process.env, dryRun = false, spawnSyncFn = spawnSync, requireDoor = doorRefusal, log = console.log, door = directWebLaunch } = {}) {
  const refusal = webBuildDoorRefusal({ appRoot, env, spawnSyncFn, requireDoor });
  if (refusal) throw doorError(refusal);
  for (const step of steps) {
    const invocation = resolveInvocation(step, { appRoot, baseEnv: env });
    log(`${dryRun ? "[dry-run] " : ""}${[invocation.cmd, ...invocation.args].join(" ")}`);
    if (dryRun) continue;
    const target = door(invocation.cmd, invocation.args, { env: invocation.env, stepEnv: step.env, cwd: invocation.cwd, exists: existsSync });
    const result = spawnSyncFn(target.command, target.args, { cwd: invocation.cwd, env: target.env ? { ...invocation.env, ...target.env } : invocation.env, stdio: "inherit" });
    if (result.error) throw result.error;
    if (result.status !== 0) return result.status ?? 1;
  }
  return 0;
}

export async function main(argv = process.argv.slice(2), { env = process.env, requireDoor = doorRefusal, spawnSyncFn = spawnSync, loadConfig = loadAppConfig, log = console.log } = {}) {
  const opts = parseWebBuildArgs(argv);
  const appRoot = path.dirname(path.resolve(opts.config));
  const refusal = webBuildDoorRefusal({ appRoot, env, spawnSyncFn, requireDoor });
  if (refusal) throw doorError(refusal);
  const real = (p) => { try { return fs.realpathSync(p); } catch { return path.resolve(p); } };
  if (env.RK_GATE_WEB_BUILT && real(env.RK_GATE_WEB_BUILT) === real(appRoot)) { log(`right-release web-build: skipped; the door already produced the declared web outputs of ${appRoot} for this run`); return 0; }
  const { config } = await loadConfig(opts.config);
  const status = runWebBuild(planWebBuild(config), { appRoot, env, dryRun: opts.dryRun, spawnSyncFn, requireDoor, log });
  // The web files are finished here: a mock in them is refused now, not after the app around them was compiled.
  const platform = { win32: "win", darwin: "mac" }[process.platform];
  const dirs = status === 0 && !opts.dryRun ? frontendBundleDirs({ root: appRoot, target: config.targets?.[platform] }).filter((dir) => existsSync(dir)) : [];
  if (dirs.length) assertNoWebBundleMocks(dirs, "the web build");
  return status;
}

if (invokedDirectly(import.meta.url)) {
  main().then((code) => { process.exitCode = code; }, (error) => {
    console.error(`right-release web-build: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    process.exitCode = 1;
  });
}
