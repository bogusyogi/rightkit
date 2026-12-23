#!/usr/bin/env node
// Stop running app processes by exact name before a build, from config `stopProcesses`:
//   right-release kill-processes --platform mac|win [--config <file>]
// Windows mandatory-locks a running .exe, so a leftover app makes every rebuild fail with "Access is
// denied". Exact-name matching only (`pkill -x`, `taskkill /IM`): never a command-line scan, which would
// also match the build that is running it. No-op when nothing is running. Refused by hand: it runs only
// as a step right-release runs inside a build (the door).
import { spawnSync } from "node:child_process";
import { doorRefusal } from "./door.mjs";
import { invokedDirectly } from "./invoked-directly.mjs";
import { CommandSpecError, loadAppConfig } from "./command-spec.mjs";
import { defaultReleaseConfigFile } from "./release-config.mjs";

const fail = (message) => { throw new CommandSpecError(message); };

// A process name is a plain file name: no path separator, no pattern, no spaces.
const NAME = /^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/;

export function validateProcessNames(list, label) {
  if (!Array.isArray(list) || !list.length) fail(`${label} must be a non-empty list of process names`);
  for (const [index, name] of list.entries()) {
    if (typeof name !== "string" || !NAME.test(name)) fail(`${label}[${index}] must be a plain process name, not a path or pattern`);
  }
  return [...list];
}

// The stop command for each name on a platform. Exit codes are not read: a name that is not running is the normal case.
export function stopCommands(names, platform) {
  return names.map((name) => (platform === "win"
    ? { cmd: "taskkill", args: ["/F", "/IM", name], options: { stdio: "ignore", windowsHide: true } }
    : { cmd: "pkill", args: ["-x", name], options: { stdio: "ignore" } }));
}

export async function main(argv = process.argv.slice(2), { doorRefusal: refuse = doorRefusal, run = spawnSync } = {}) {
  const flags = { config: defaultReleaseConfigFile() };
  for (let i = 0; i < argv.length; i += 2) {
    if (!["--platform", "--config"].includes(argv[i]) || !argv[i + 1]) fail(`unknown kill-processes argument: ${argv[i]}`);
    flags[argv[i].slice(2)] = argv[i + 1];
  }
  if (!["mac", "win"].includes(flags.platform)) fail("usage: kill-processes --platform mac|win [--config <file>]");
  const { config, appRoot } = await loadAppConfig(flags.config);
  const refusal = refuse({ cwd: appRoot, command: "right-release kill-processes" });
  if (refusal) fail(refusal);
  const names = validateProcessNames(config?.stopProcesses?.[flags.platform], `stopProcesses.${flags.platform}`);
  for (const step of stopCommands(names, flags.platform)) run(step.cmd, step.args, step.options);
  console.log(`right-release kill-processes: stopped any running instance of ${names.join(", ")}`);
  return 0;
}

if (invokedDirectly(import.meta.url)) {
  main().then((code) => { process.exitCode = code; }, (error) => {
    console.error(`right-release kill-processes: ${error.code ? `[${error.code}] ` : ""}${error.message}`);
    process.exitCode = 1;
  });
}
