import fs from "node:fs";
import path from "node:path";

export const RUN_RECORD_SCHEMA = "rightkit.gate-run/1";
export const RUN_RECORD_KEEP_MS = 30 * 24 * 60 * 60 * 1000;

export const pidAlive = (pid) => { try { process.kill(pid, 0); return true; } catch (e) { return e?.code === "EPERM"; } };

const writeAtomic = (file, value) => { const tmp = `${file}.${process.pid}.tmp`; fs.writeFileSync(tmp, `${JSON.stringify(value, null, 1)}\n`); fs.renameSync(tmp, file); };

export const recordsRun = (argv) => Array.isArray(argv) && (argv.includes("--to") || argv[0] === "clippy" || argv[0] === "check");

export function closeDeadRuns(dir, { now = () => new Date(), isAlive = pidAlive, self = process.pid, keepMs = RUN_RECORD_KEEP_MS } = {}) {
  const closed = [];
  let names;
  try { names = fs.readdirSync(dir).filter((n) => n.endsWith(".json")); } catch { return closed; }
  for (const name of names) {
    const file = path.join(dir, name);
    let record;
    try { record = JSON.parse(fs.readFileSync(file, "utf8")); } catch { continue; }
    if (record?.schema !== RUN_RECORD_SCHEMA) continue;
    if (record.status !== "running") {
      if (Number.isFinite(Date.parse(record.endedAt)) && now().getTime() - Date.parse(record.endedAt) > keepMs) { try { fs.rmSync(file, { force: true }); } catch {  } }
      continue;
    }
    if (record.pid === self || isAlive(record.pid)) continue;
    const ended = {
      ...record, status: "ended-without-verdict", exit: null, endedAt: now().toISOString(),
      end: { by: `gate pid ${self}, the next run on this host`, reason: "the gate process was gone and had written no end: it was killed, it crashed, or the host stopped" },
    };
    try { writeAtomic(file, ended); closed.push({ ...ended, file }); } catch {  }
  }
  return closed;
}

export function openRunRecord({ dir, argv, cwd = process.cwd(), pid = process.pid, now = () => new Date() }) {
  const startedAt = now().toISOString();
  const file = path.join(dir, `${startedAt.replace(/[:.]/g, "-")}-${pid}.json`);
  const base = { schema: RUN_RECORD_SCHEMA, pid, cwd, argv: [...argv].map(String), startedAt, status: "running" };
  fs.mkdirSync(dir, { recursive: true });
  writeAtomic(file, base);
  let done = false;
  return {
    file, startedAt,
    end({ status, exit = null, by = null, reason = null }) {
      if (done) return false;
      done = true;
      try { writeAtomic(file, { ...base, status, exit, endedAt: now().toISOString(), end: { by, reason } }); return true; } catch { return false; }
    },
  };
}

export function endOf({ exit, signal = null, crash = null }) {
  if (crash) return { status: "crashed", exit, by: "the gate itself", reason: `uncaught ${String(crash?.stack ?? crash).split("\n").slice(0, 3).join(" | ")}` };
  if (signal) return { status: "cancelled", exit, by: `a ${signal} sent to the gate process`, reason: "the run was told to stop; the sender is not known to the gate" };
  return { status: exit === 0 ? "passed" : "failed", exit, by: "the gate itself", reason: exit === 0 ? null : "a stage or check did not pass; see the run's log" };
}
