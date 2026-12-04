import fs from "node:fs";
import path from "node:path";

export const RUN_RECORD_SCHEMA = "rightkit.gate-run/1";
export const RUN_RECORD_KEEP_MS = 30 * 24 * 60 * 60 * 1000;

export const pidAlive = (pid) => { try { process.kill(pid, 0); return true; } catch (e) { return e?.code === "EPERM"; } };

const writeAtomic = (file, value) => { const tmp = `${file}.${process.pid}.tmp`; fs.writeFileSync(tmp, `${JSON.stringify(value, null, 1)}\n`); fs.renameSync(tmp, file); };

// Who started a run (SSOT 1.4 item 43: "a cancelled or killed run writes why and by whom"). Only identities, never a token or secret value:
// the agent session and its process, and the gate's parent process. A stop is then attributed from whether that launcher outlived the run.
export function launcherOf({ env = process.env, ppid = process.ppid } = {}) {
  const pick = (name) => (typeof env?.[name] === "string" && /^[\w.:-]{1,128}$/.test(env[name]) ? env[name] : null);
  const agentPid = Number(pick("CLAUDE_PID")) || null;
  return {
    session: pick("CLAUDE_CODE_SESSION_ID") ?? pick("CODEX_SESSION_ID") ?? null,
    agent: pick("AI_AGENT") ?? (pick("CLAUDE_CODE_SESSION_ID") ? "claude" : null),
    agentPid, parentPid: Number.isInteger(ppid) && ppid > 0 ? ppid : null,
  };
}
const nameOf = (l) => (l?.session ? `${l.agent ?? "agent"} session ${l.session}${l.agentPid ? ` (pid ${l.agentPid})` : ""}` : l?.parentPid ? `parent process ${l.parentPid}` : "an unrecorded launcher");
const launcherAlive = (l, isAlive) => { const pid = l?.agentPid ?? l?.parentPid; return pid ? isAlive(pid) : null; };
export function attributeStop(launcher, { isAlive = pidAlive, signal = null } = {}) {
  const alive = launcherAlive(launcher, isAlive);
  const name = nameOf(launcher);
  if (signal === "SIGINT") return { by: `${name}: an interrupt (Ctrl+C) in the terminal or harness that ran the gate`, launcherAlive: alive };
  if (alive === false) return { by: `${name}: the launcher ended first, and its end took the run with it (session closed, task stopped or harness exited)`, launcherAlive: alive };
  if (alive === true) return { by: `${name} was still running: a process kill from outside the gate while its launcher lived (most often that session's own task stop)${signal ? `, signal ${signal}` : ""}`, launcherAlive: alive };
  return { by: `${name}${signal ? `, signal ${signal}` : ""}; whether the launcher outlived the run is unknown`, launcherAlive: alive };
}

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
      end: { by: attributeStop(record.launcher, { isAlive }).by, reason: "the gate process was gone and had written no end: it was killed, it crashed, or the host stopped", closedBy: `gate pid ${self}, the next run on this host` },
    };
    try { writeAtomic(file, ended); closed.push({ ...ended, file }); } catch {  }
  }
  return closed;
}

export function openRunRecord({ dir, argv, cwd = process.cwd(), pid = process.pid, now = () => new Date(), launcher = launcherOf() }) {
  const startedAt = now().toISOString();
  const file = path.join(dir, `${startedAt.replace(/[:.]/g, "-")}-${pid}.json`);
  const base = { schema: RUN_RECORD_SCHEMA, pid, cwd, argv: [...argv].map(String), startedAt, status: "running", launcher };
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

export function endOf({ exit, signal = null, crash = null, launcher = launcherOf(), isAlive = pidAlive }) {
  if (crash) return { status: "crashed", exit, by: "the gate itself", reason: `uncaught ${String(crash?.stack ?? crash).split("\n").slice(0, 3).join(" | ")}` };
  if (signal) return { status: "cancelled", exit, by: attributeStop(launcher, { isAlive, signal }).by, reason: `the run was told to stop (${signal})` };
  return { status: exit === 0 ? "passed" : "failed", exit, by: "the gate itself", reason: exit === 0 ? null : "a stage or check did not pass; see the run's log" };
}
