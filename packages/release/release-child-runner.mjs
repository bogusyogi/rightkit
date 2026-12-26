#!/usr/bin/env node
// Runs one release child in its own process group (see releaseChildSync in release-child.mjs). Usage:
//   node release-child-runner.mjs <limit-ms> <piped|inherit> <command> [args...]
// At the limit, or when this runner is told to stop, the child's whole group is ended; the exit status is then 124 at the limit.
import { spawn } from "./background-process.mjs";
import { RELEASE_CHILD_TIMEOUT_EXIT, stopProcessTree } from "./release-child.mjs";

const [limitText, mode, command, ...args] = process.argv.slice(2);
const limitMs = Number(limitText);
const posix = process.platform !== "win32";
const inherit = mode === "inherit";
const stopGraceMs = 5000;

let child;
try {
  child = spawn(command, args, { detached: posix, stdio: inherit ? "inherit" : ["ignore", "pipe", "pipe"] });
} catch (error) {
  process.stderr.write(`release child could not start ${command}: ${error.message}\n`);
  process.exit(127);
}

let timedOut = false;
let startFailed = false;
let exited = null;
let failsafe = null;

if (!inherit) {
  child.stdout.pipe(process.stdout);
  child.stderr.pipe(process.stderr);
}

const limit = setTimeout(() => {
  timedOut = true;
  process.stderr.write(`release child timed out after ${limitMs} ms: ${command}\n`);
  stopProcessTree(child.pid, "SIGKILL");
}, limitMs);

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(signal, () => stopProcessTree(child.pid, signal));
}

child.on("error", (error) => {
  startFailed = true;
  process.stderr.write(`release child could not start ${command}: ${error.message}\n`);
  clearTimeout(limit);
  process.exitCode = 127;
});

child.on("exit", (code) => {
  exited = code;
  // What the child started and left running is ended with it, so nothing holds the pipes or the image after the release ends.
  if (posix) stopProcessTree(child.pid, "SIGKILL");
  // If something escaped the group and keeps the pipes open, do not wait for it past the grace period.
  failsafe = setTimeout(() => process.exit(timedOut ? RELEASE_CHILD_TIMEOUT_EXIT : (exited ?? 1)), stopGraceMs);
});

child.on("close", () => {
  clearTimeout(limit);
  clearTimeout(failsafe);
  if (startFailed) return;
  process.exitCode = timedOut ? RELEASE_CHILD_TIMEOUT_EXIT : (exited ?? 1);
});
