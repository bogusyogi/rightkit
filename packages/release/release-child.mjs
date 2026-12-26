import { spawn, spawnSync } from "./background-process.mjs";

// Every time limit a release child process gets is named here, once. A notarization wait took up to 499 seconds on record,
// so the long limit is generous; a quick query or mount has ten minutes.
export const RELEASE_CHILD_TIMEOUT_MS = Object.freeze({
  quick: 10 * 60 * 1000,
  long: 60 * 60 * 1000,
});

// The one synchronous run helper for release children: a deadline always applies, and a caller's own deadline wins.
// A child stopped by its deadline comes back with result.error.code === "ETIMEDOUT", which callers report as a failure.
export function releaseChildSync(command, args, options = {}, tier = "quick") {
  return spawnSync(command, args, { ...options, timeout: options.timeout ?? RELEASE_CHILD_TIMEOUT_MS[tier] });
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

// A wrapper around a child that runs for the whole release: SIGINT and SIGTERM reach the child, and the wrapper exits when it does.
// The wrapper sets no deadline of its own, because the child it wraps is a whole release (its steps carry their own limits).
export function spawnReleaseWrapper(command, args, options) {
  const child = spawn(command, args, options);
  const forward = (signal) => {
    if (child.exitCode === null && child.signalCode === null) child.kill(signal);
  };
  const onInterrupt = () => forward("SIGINT");
  const onTerminate = () => forward("SIGTERM");
  process.on("SIGINT", onInterrupt);
  process.on("SIGTERM", onTerminate);
  child.once("exit", () => {
    process.off("SIGINT", onInterrupt);
    process.off("SIGTERM", onTerminate);
  });
  return child;
}
