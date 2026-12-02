import { spawn, spawnSync } from "./background-process.mjs";
import { brokerClientInvocation } from "./broker-client.mjs";
import { PARKED_LINE, RELEASED_LINE } from "./start-barrier.mjs";

// The stall watchdog's clock. Time the step spent parked at the gate's start barrier, and time the host was suspended
// (a monitor tick that arrives far later than scheduled: Modern Standby froze every process, Dell 2026-12-02 18:50-19:14),
// count toward neither limit: the step was not running, so it cannot have stalled.
export function progressClock({ inactivityMs, absoluteMs, tickMs, now = Date.now() }) {
  const lateTickMs = tickMs * 2 + 5000;
  let started = now;
  let lastProgress = now;
  let lastTick = now;
  let parked = false;
  let pausedMs = 0;
  return {
    progress(at) { lastProgress = at; },
    output(text, at) {
      const value = String(text);
      const parkedAt = value.lastIndexOf(PARKED_LINE);
      const releasedAt = value.lastIndexOf(RELEASED_LINE);
      if (parkedAt > releasedAt) parked = true;
      else if (releasedAt > parkedAt) parked = false;
      lastProgress = at;
    },
    tick(at) {
      const gap = at - lastTick;
      lastTick = at;
      const frozen = gap > lateTickMs ? gap - tickMs : 0;
      if (frozen > 0) { started += frozen; lastProgress += frozen; pausedMs += frozen; }
      if (parked) { started += Math.max(0, gap - frozen); lastProgress = at; }
      if (at - started > absoluteMs) return `absolute limit exceeded (${Math.round(absoluteMs / 60000)}m)`;
      if (at - lastProgress > inactivityMs) return `no output, file, or CPU progress for ${Math.round(inactivityMs / 60000)}m`;
      return null;
    },
    get parked() { return parked; },
    get suspendedMs() { return pausedMs; },
  };
}

const MANAGED_REQUEST_PATTERN = /\brightkit(?: managed-agent)?: request ([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\b/gi;
export const RELEASE_LIVENESS_OWNER_MARGIN_MS = 5 * 60 * 1000;

export function latestManagedRequestId(value, fallback = null) {
  let latest = fallback;
  for (const match of String(value ?? "").matchAll(MANAGED_REQUEST_PATTERN)) latest = match[1].toLowerCase();
  return latest;
}

export function firstManagedRequestId(value) {
  MANAGED_REQUEST_PATTERN.lastIndex = 0;
  return MANAGED_REQUEST_PATTERN.exec(String(value ?? ""))?.[1]?.toLowerCase() ?? null;
}

export function releaseProgressLimits(env = process.env, { livenessOwnerTimeoutMs = null } = {}) {
  const configuredInactivityMs = Number(env.RIGHT_RELEASE_STALL_MS ?? 10 * 60 * 1000);
  const absoluteMs = Number(env.RIGHT_RELEASE_ABSOLUTE_MS ?? 4 * 60 * 60 * 1000);
  const ownerTimeoutMs = livenessOwnerTimeoutMs === null ? null : Number(livenessOwnerTimeoutMs);
  if (![configuredInactivityMs, absoluteMs, ...(ownerTimeoutMs === null ? [] : [ownerTimeoutMs])].every((value) => Number.isFinite(value) && value > 0)) {
    throw new Error("release progress limits must be positive finite milliseconds");
  }
  const inactivityMs = ownerTimeoutMs === null
    ? configuredInactivityMs
    : Math.max(configuredInactivityMs, ownerTimeoutMs + RELEASE_LIVENESS_OWNER_MARGIN_MS);
  if (absoluteMs <= inactivityMs) throw new Error("RIGHT_RELEASE_ABSOLUTE_MS must exceed effective release inactivity limit");
  return Object.freeze({ inactivityMs, absoluteMs });
}

function runRightkitControl(args, { cwd, env, timeoutMs = 30_000 } = {}) {
  return new Promise((resolve) => {
    let launch;
    try { launch = brokerClientInvocation("rustright", args, { cwd, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true }, { probe: spawnSync }); }
    catch (error) { resolve(Object.freeze({ code: 125, output: "", timedOut: false, error: error.message })); return; }
    const control = spawn(launch.command, launch.args, launch.options);
    let output = "";
    let timedOut = false;
    const append = (chunk) => { output = `${output}${chunk}`.slice(-64 * 1024); };
    control.stdout.on("data", append);
    control.stderr.on("data", append);
    const timer = setTimeout(() => {
      timedOut = true;
      control.kill("SIGTERM");
      setTimeout(() => control.kill("SIGKILL"), 1_000).unref();
    }, timeoutMs);
    timer.unref();
    control.once("error", (error) => {
      clearTimeout(timer);
      resolve(Object.freeze({ code: 125, output, timedOut, error: error.message }));
    });
    control.once("exit", (code, signal) => {
      clearTimeout(timer);
      resolve(Object.freeze({ code: code ?? 125, signal, output, timedOut }));
    });
  });
}

export function terminalResultFromOutput(output) {
  for (const line of String(output ?? "").split(/\r?\n/).reverse()) {
    try {
      const candidate = JSON.parse(line);
      if (candidate?.type === "RESULT" && typeof candidate.status === "string") return candidate;
    } catch {  }
  }
  return null;
}

export async function cancelAndReapManagedRequest(id, { cwd = process.cwd(), env = process.env, run = runRightkitControl } = {}) {
  if (!id) return Object.freeze({ status: "NO_MANAGED_REQUEST" });
  const cancel = await run(["cancel", id], { cwd, env });
  const attach = await run(["attach", id], { cwd, env });
  const terminal = terminalResultFromOutput(attach.output);
  if (!terminal) {
    throw new Error(`broker cancellation for ${id} lacked terminal RESULT (cancel=${cancel.code}, attach=${attach.code}${attach.timedOut ? ", attach-timeout" : ""})`);
  }
  return Object.freeze({ status: terminal.status, id, exitCode: terminal.exitCode, receipt: terminal.receipt ?? null, cancelExitCode: cancel.code, attachExitCode: attach.code });
}
