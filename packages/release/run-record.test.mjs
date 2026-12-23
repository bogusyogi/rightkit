import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { attributeStop, closeDeadRuns, endOf, launcherOf, openRunRecord, recordsRun, RUN_RECORD_SCHEMA } from "./run-record.mjs";

const tmp = () => fs.mkdtempSync(path.join(os.tmpdir(), "rk-run-record-"));
const read = (f) => JSON.parse(fs.readFileSync(f, "utf8"));

test("a run is recorded running at the start and rewritten once at the end", () => {
  const dir = tmp();
  const r = openRunRecord({ dir, argv: ["--to", "compile"], cwd: "D:/x", pid: 4242, now: () => new Date("2026-11-30T01:00:00Z") });
  assert.equal(read(r.file).status, "running");
  assert.equal(read(r.file).schema, RUN_RECORD_SCHEMA);
  assert.equal(r.end({ status: "passed", exit: 0, by: "the gate itself" }), true);
  assert.equal(r.end({ status: "failed", exit: 1 }), false, "the end is written once");
  const done = read(r.file);
  assert.equal(done.status, "passed"); assert.equal(done.exit, 0); assert.deepEqual(done.argv, ["--to", "compile"]); assert.ok(done.endedAt);
});

test("a run whose process is gone and wrote no end is closed by the next run, and said to be so", () => {
  const dir = tmp();
  const dead = openRunRecord({ dir, argv: ["--to", "qualify"], pid: 111 });
  const live = openRunRecord({ dir, argv: ["--to", "compile"], pid: 222 });
  const closed = closeDeadRuns(dir, { isAlive: (pid) => pid === 222, self: 333 });
  assert.equal(closed.length, 1); assert.equal(closed[0].pid, 111); assert.equal(closed[0].file, dead.file);
  const record = read(dead.file);
  assert.equal(record.status, "ended-without-verdict"); assert.match(record.end.reason, /killed|crashed|stopped/); assert.match(record.end.closedBy, /pid 333/); assert.match(record.end.by, /launcher/);
  assert.equal(read(live.file).status, "running", "a live run is left alone");
  assert.deepEqual(closeDeadRuns(dir, { isAlive: (pid) => pid === 222, self: 333 }), [], "a closed record is not closed twice");
});

test("an ended record older than the keep time is removed; a recent one stays", () => {
  const dir = tmp();
  const old = openRunRecord({ dir, argv: ["--to", "check"], pid: 1, now: () => new Date("2026-01-01T00:00:00Z") }); old.end({ status: "passed", exit: 0 });
  const recent = openRunRecord({ dir, argv: ["--to", "check"], pid: 2, now: () => new Date("2026-11-29T00:00:00Z") }); recent.end({ status: "failed", exit: 1 });
  closeDeadRuns(dir, { now: () => new Date("2026-11-30T00:00:00Z"), isAlive: () => false, self: 9 });
  assert.equal(fs.existsSync(old.file), false); assert.equal(fs.existsSync(recent.file), true);
});

test("the end says who ended the run: a signal, a crash, or the gate's own exit", () => {
  assert.deepEqual(endOf({ exit: 0 }), { status: "passed", exit: 0, by: "the gate itself", reason: null });
  assert.equal(endOf({ exit: 1 }).status, "failed");
  const cancelled = endOf({ exit: 130, signal: "SIGINT" });
  assert.equal(cancelled.status, "cancelled"); assert.match(cancelled.by, /Ctrl\+C/); assert.match(cancelled.reason, /SIGINT/);
  const crashed = endOf({ exit: 2, crash: new Error("boom") });
  assert.equal(crashed.status, "crashed"); assert.match(crashed.reason, /boom/);
});

test("only stage runs, the clippy route and checks are recorded", () => {
  assert.equal(recordsRun(["--to", "compile", "--commit", "abc"]), true);
  assert.equal(recordsRun(["clippy"]), true);
  assert.equal(recordsRun(["check", "--full-a"]), true);
  assert.equal(recordsRun(["gate-output", "--repo", "x"]), false);
  assert.equal(recordsRun(undefined), false);
});

test("a stop names who: the launching session, and whether it outlived the run (SSOT 1.4 item 43)", () => {
  const launcher = launcherOf({ env: { CLAUDE_CODE_SESSION_ID: "s-1", CLAUDE_PID: "500", AI_AGENT: "claude", CLAUDE_CODE_MESSAGING_TOKEN: "secret" }, ppid: 499 });
  assert.deepEqual(launcher, { session: "s-1", agent: "claude", agentPid: 500, parentPid: 499 });
  assert.ok(!JSON.stringify(launcher).includes("secret"), "no token is recorded");
  assert.match(attributeStop(launcher, { isAlive: () => false }).by, /claude session s-1 \(pid 500\): the launcher ended first/);
  assert.match(attributeStop(launcher, { isAlive: () => true, signal: "SIGTERM" }).by, /was still running: a process kill from outside the gate.*SIGTERM/);
  assert.match(endOf({ exit: 143, signal: "SIGTERM", launcher, isAlive: () => true }).by, /claude session s-1/);
  const dir = tmp();
  const run = openRunRecord({ dir, argv: ["--to", "check"], pid: 777, launcher });
  assert.deepEqual(read(run.file).launcher, launcher);
  const [closed] = closeDeadRuns(dir, { isAlive: (pid) => pid === 500, self: 1 });
  assert.match(closed.end.by, /claude session s-1 \(pid 500\) was still running/);
  assert.match(attributeStop(launcherOf({ env: {}, ppid: 0 }), { isAlive: () => true }).by, /unrecorded launcher.*unknown/);
});
