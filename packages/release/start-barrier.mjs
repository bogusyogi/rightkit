import { readFileSync } from "node:fs";

// The gate starts a door run's package build while its compile stage still runs (rightkit-gate parkPackageBuild).
// RIGHT_RELEASE_START_BARRIER names the file the gate writes once: {"go":true,"env":{...}} when the compile stage
// closed, with the environment that stage produced, or {"stop":"<reason>"}. RIGHT_RELEASE_START_BARRIER_PID is the
// gate's process; when it is gone the build ends. Work that reads only the commit's sources runs before the barrier;
// anything that reads what the compile stage produces waits for it.
export const START_BARRIER_ENV = "RIGHT_RELEASE_START_BARRIER";
export const START_BARRIER_PID_ENV = "RIGHT_RELEASE_START_BARRIER_PID";

export const PARKED_LINE = "right-release: ready; parked until the gate's compile stage closes";
export const RELEASED_LINE = "right-release: released; the gate's compile stage closed";

export const startBarrierOf = (env = process.env) => env[START_BARRIER_ENV] || null;

const pidAlive = (pid) => { try { process.kill(pid, 0); return true; } catch (error) { return error.code === "EPERM"; } };

export async function awaitStartBarrier({ env = process.env, log = console.log, pollMs = 25, beatMs = 120000, readFile = (f) => readFileSync(f, "utf8"), alive = pidAlive, cancelled = () => false } = {}) {
  const file = startBarrierOf(env);
  if (!file) return { go: true, env: {} };
  const owner = Number(env[START_BARRIER_PID_ENV]);
  let beat = Date.now();
  for (;;) {
    if (cancelled()) return { go: false, reason: "no longer waited for" };
    let message = null;
    try { message = JSON.parse(readFile(file)); } catch {  }
    if (message?.go === true) {
      const given = Object.fromEntries(Object.entries(message.env ?? {}).filter(([, value]) => typeof value === "string"));
      return { go: true, env: given };
    }
    if (typeof message?.stop === "string") return { go: false, reason: `the gate stopped this package build before it began: ${message.stop}` };
    if (Number.isInteger(owner) && owner > 0 && !alive(owner)) return { go: false, reason: `the gate (pid ${owner}) that started this package build is gone; nothing was built` };
    if (Date.now() - beat >= beatMs) { log("right-release: still parked; the gate's compile stage has not closed yet"); beat = Date.now(); }
    await new Promise((resolve) => setTimeout(resolve, pollMs));
  }
}
