import { fileURLToPath } from "node:url";
import { spawn, spawnSync } from "./background-process.mjs";

// Every time limit a release child process gets is named here, once. A notarization wait took up to 499 seconds on record,
// so the long limit is generous; a quick query or mount has ten minutes.
export const RELEASE_CHILD_TIMEOUT_MS = Object.freeze({
  quick: 10 * 60 * 1000,
  long: 60 * 60 * 1000,
});

// The exit status of a release child that was ended at its limit (the conventional status of timeout(1)).
export const RELEASE_CHILD_TIMEOUT_EXIT = 124;

const RUNNER = fileURLToPath(new URL("./release-child-runner.mjs", import.meta.url));

// Ends a process and everything it started. On macOS and Linux the child leads its own process group, so the group is ended as a whole;
// on Windows the process tree is ended with taskkill. A process that has already ended is not an error.
export function stopProcessTree(pid, signal = "SIGKILL") {
  if (!Number.isInteger(pid) || pid <= 0) return;
  if (process.platform === "win32") {
    spawnSync("taskkill", ["/T", "/F", "/PID", String(pid)], { stdio: "ignore" });
    return;
  }
  try { process.kill(-pid, signal); } catch { /* the group has already ended */ }
}

// The one synchronous run helper for release children. The child runs in its own process group, under the runner, which ends the
// whole group at the limit (status RELEASE_CHILD_TIMEOUT_EXIT, with a message on stderr) and when it is told to stop. A caller's own limit wins.
// Output is captured unless stdio is "inherit". The runner is a separate process, so a grandchild that holds the pipes cannot keep this call waiting.
export function releaseChildSync(command, args = [], options = {}, tier = "quick") {
  const { timeout, stdio, ...rest } = options;
  const limit = timeout ?? RELEASE_CHILD_TIMEOUT_MS[tier];
  const inherit = stdio === "inherit";
  return spawnSync(process.execPath, [RUNNER, String(limit), inherit ? "inherit" : "piped", command, ...args], {
    ...rest,
    stdio: inherit ? "inherit" : ["ignore", "pipe", "pipe"],
  });
}

// The first non-empty of the error, stderr, stdout, then the exit status (or signal). An empty stderr never hides the rest.
export function childFailureText(result) {
  const candidates = [result?.error?.message, result?.stderr, result?.stdout, result?.status ?? result?.signal];
  for (const candidate of candidates) {
    const text = candidate == null ? "" : String(candidate).trim();
    if (text) return text;
  }
  return "no output";
}

// A wrapper around a child that runs for the whole release: the child leads its own process group, SIGINT, SIGTERM and SIGHUP (its terminal
// closed) reach the whole group, and what it left running is ended when it exits. The wrapper sets no deadline of its own, because the child it wraps is a whole
// release (its steps carry their own limits).
export function spawnReleaseWrapper(command, args, options) {
  const posix = process.platform !== "win32";
  const child = spawn(command, args, { ...options, detached: posix });
  const forward = (signal) => {
    if (child.exitCode === null && child.signalCode === null) stopProcessTree(child.pid, signal);
  };
  const onInterrupt = () => forward("SIGINT");
  const onTerminate = () => forward("SIGTERM");
  const onHangup = () => forward("SIGHUP");
  process.on("SIGINT", onInterrupt);
  process.on("SIGTERM", onTerminate);
  process.on("SIGHUP", onHangup);
  child.once("exit", () => {
    if (posix) stopProcessTree(child.pid, "SIGKILL");
    process.off("SIGINT", onInterrupt);
    process.off("SIGTERM", onTerminate);
    process.off("SIGHUP", onHangup);
  });
  return child;
}
