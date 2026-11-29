// A gate run's own record that it started and how it ended (Adrian's list, 30 Nov 2026: "when a run is cancelled or killed, it must write why and by whom,
// and the result file must say it ended. A run cannot just stop silently"). CodeRight's Dell run of 29 Nov ended at 12:54Z with a log that simply stopped:
// its result file held one line, "start", for a day, and nobody knew the run was dead.
//
// One JSON file per run under `<gate runs root>/records/`. It is written `running` before anything else happens and rewritten once at the end with the
// status, the exit code, and who or what ended the run. A process that is killed outright (taskkill, TerminateProcess, power loss) cannot write its own
// end, so the next gate run on the host closes every `running` record whose process is gone and says so on stderr. Nothing here can fail a run.
import fs from "node:fs";
import path from "node:path";

export const RUN_RECORD_SCHEMA = "rightkit.gate-run/1";
/** Ended records older than this are removed when the next run starts. */
export const RUN_RECORD_KEEP_MS = 30 * 24 * 60 * 60 * 1000;

/** Whether a process with this pid exists. A pid the system has given to another program reads as alive: such a record is closed by a later run, once that program is gone. */
export const pidAlive = (pid) => { try { process.kill(pid, 0); return true; } catch (e) { return e?.code === "EPERM"; } };

const writeAtomic = (file, value) => { const tmp = `${file}.${process.pid}.tmp`; fs.writeFileSync(tmp, `${JSON.stringify(value, null, 1)}\n`); fs.renameSync(tmp, file); };

/** Whether these arguments are a run worth a record: a stage run (`--to`), the clippy route, or a check. Helper commands that only print something are not. */
export const recordsRun = (argv) => Array.isArray(argv) && (argv.includes("--to") || argv[0] === "clippy" || argv[0] === "check");

/**
 * Closes every `running` record in `dir` whose process is gone, and removes ended records older than `keepMs`. Returns the records it closed, each with `file`.
 * A record this process owns, an unreadable file and a record of another schema are left alone.
 */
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
      if (Number.isFinite(Date.parse(record.endedAt)) && now().getTime() - Date.parse(record.endedAt) > keepMs) { try { fs.rmSync(file, { force: true }); } catch { /* removed by another run */ } }
      continue;
    }
    if (record.pid === self || isAlive(record.pid)) continue;
    const ended = {
      ...record, status: "ended-without-verdict", exit: null, endedAt: now().toISOString(),
      end: { by: `gate pid ${self}, the next run on this host`, reason: "the gate process was gone and had written no end: it was killed, it crashed, or the host stopped" },
    };
    try { writeAtomic(file, ended); closed.push({ ...ended, file }); } catch { /* another run closed it */ }
  }
  return closed;
}

/**
 * Writes the `running` record of this run and returns `{ file, startedAt, end }`. `end({ status, exit, by, reason })` rewrites it once; later calls do nothing.
 * `status` is `passed`, `failed`, `cancelled` or `crashed`.
 */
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

/** The status and the `end` of a run from how its process is ending: a signal it was sent, an exception nothing caught, or its exit code. */
export function endOf({ exit, signal = null, crash = null }) {
  if (crash) return { status: "crashed", exit, by: "the gate itself", reason: `uncaught ${String(crash?.stack ?? crash).split("\n").slice(0, 3).join(" | ")}` };
  if (signal) return { status: "cancelled", exit, by: `a ${signal} sent to the gate process`, reason: "the run was told to stop; the sender is not known to the gate" };
  return { status: exit === 0 ? "passed" : "failed", exit, by: "the gate itself", reason: exit === 0 ? null : "a stage or check did not pass; see the run's log" };
}
