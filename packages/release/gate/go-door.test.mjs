import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import fs from "node:fs";
import { runGoDoor, wantsGoGate, locateGate, SWITCHED_STAGES, GO_STAGES, WAIT_TIMEOUT_S } from "./go-door.mjs";

const REPO = path.resolve("/repo");

const quiet = () => {};
const fakeGate = (status, reply) => {
  const calls = [];
  const spawn = (cmd, args) => { calls.push([cmd, ...args]); return { status, stdout: reply === undefined ? "" : JSON.stringify(reply), stderr: "" }; };
  return { spawn, calls };
};
const io = (spawn, env = { RK_GATE: "/opt/gate/gate", PATH: "" }) => ({ cwd: REPO, env, spawn, exists: () => true, out: quiet, err: quiet });

test("M12: every stage (check, compile, package, ci) goes to the Go gate; anything else is not a door stage", () => {
  assert.deepEqual([...SWITCHED_STAGES], ["check", "compile", "build", "package", "ci"]);
  assert.deepEqual({ ...GO_STAGES }, { check: "check", compile: "build", build: "build", package: "package", ci: "ci" });
  for (const stage of SWITCHED_STAGES) {
    assert.equal(wantsGoGate(["--to", stage]), stage);
    assert.equal(wantsGoGate([`--to=${stage}`]), stage);
  }
  assert.equal(wantsGoGate(["--to", "dev"]), null);
  assert.equal(wantsGoGate(["check", "--commit", "abc"]), null);
});

test("M12: the door sends each stage to the Go gate and never to the legacy gate", () => {
  for (const [stage, target] of [["check", "check"], ["compile", "build"], ["build", "build"], ["package", "package"]]) {
    const g = fakeGate(0, { status: "pass", class_a: { checks: [] } });
    assert.equal(runGoDoor(["--to", stage], io(g.spawn)), 0, stage);
    assert.deepEqual(g.calls[0], ["/opt/gate/gate", "run", REPO, "--to", target, "--commit", "HEAD", "--json"]);
  }
  const unsupported = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "dev"], io(unsupported.spawn)), 2);
  assert.equal(unsupported.calls.length, 0, "an unknown stage runs nothing, not the old gate");
  const src = fs.readFileSync(new URL("./go-door.mjs", import.meta.url), "utf8");
  assert.doesNotMatch(src, /import[^;]*legacy-main/, "the door does not import the legacy gate");
});

test("M12: --workspace ids are passed through unchanged, in order, in both spellings", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "check", "--workspace", "crate-x", "--workspace=Web_App.1"], io(g.spawn)), 0);
  assert.deepEqual(g.calls[0], ["/opt/gate/gate", "run", REPO, "--to", "check", "--commit", "HEAD", "--json", "--workspace", "crate-x", "--workspace", "Web_App.1"]);
});

test("door: a pass is 0, a failed check is 1, and a local host asks the running service", () => {
  const pass = fakeGate(0, { status: "pass", class_a: { checks: [] } });
  assert.equal(runGoDoor(["--to", "check"], io(pass.spawn)), 0);
  assert.deepEqual(pass.calls[0], ["/opt/gate/gate", "run", REPO, "--to", "check", "--commit", "HEAD", "--json"]);
  const fail = fakeGate(1, { status: "class-a-failed", class_a: { checks: [{ id: "rustfmt", status: "fail", log: "/l" }] } });
  assert.equal(runGoDoor(["--to", "check"], io(fail.spawn)), 1);
});

test("door: hosted CI runs gate ci, and needs its own GATE_HOME", () => {
  const ci = fakeGate(0, { status: "pass", final: "pass" });
  assert.equal(runGoDoor(["--to", "check", "--commit", "abc"], io(ci.spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/tmp/h" })), 0);
  assert.equal(ci.calls[0][1], "ci");
  const none = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "check"], io(none.spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true" })), 2);
  assert.equal(none.calls.length, 0);
});

test("door: the gate's 3 (down) and 4 (timed out), a refused list and a queued check are 2, never 0 or 3", () => {
  for (const [status, reply] of [[3, undefined], [4, { request: "r1" }], [2, { status: "bad-config", problems: ["x"] }], [0, { status: "queued", jobs: [{ job: "j" }] }], [0, undefined]]) {
    assert.equal(runGoDoor(["--to", "check"], io(fakeGate(status, reply).spawn)), 2, `gate exit ${status} ${JSON.stringify(reply)}`);
  }
});

test("door: no gate on the host is 2 with nothing run, and refused flags are refused", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "check"], { ...io(g.spawn, { PATH: "" }), exists: () => false }), 2);
  for (const flag of ["--no-broker", "--all-units-exception", "--worktree"]) assert.equal(runGoDoor(["--to", "check", flag, "x"], io(g.spawn)), 2, flag);
  assert.equal(g.calls.length, 0);
  const b = path.resolve("/b");
  assert.equal(locateGate({ env: { PATH: [path.resolve("/a"), b].join(path.delimiter) }, platform: process.platform, exists: (p) => p === path.join(b, process.platform === "win32" ? "gate.exe" : "gate") }), path.join(b, process.platform === "win32" ? "gate.exe" : "gate"));
});

test("T75: names others import still resolve after the door changed", async () => {
  const gateFile = await import("../bin/rightkit-gate.mjs");
  assert.equal(typeof gateFile.main, "function", "scripts/sim/door-lifecycle.mjs imports main");
  assert.equal(typeof gateFile.externalInputs, "function", "scripts/ci/run-deterministic-scans.mjs imports externalInputs");
  const door = await import("../door.mjs");
  assert.equal(typeof door.requireDoor, "function", "ScrapeRight imports requireDoor");
});

test("M12: a queued compile or package waits for every job, and a workspace run keeps its ids", () => {
  const calls = [];
  const spawn = (cmd, args) => {
    calls.push([cmd, ...args]);
    if (args[0] === "run") return { status: 0, stdout: JSON.stringify({ status: "queued", jobs: [{ job: "j1", workspace: "app", new: true }] }), stderr: "" };
    return { status: 0, stdout: "pass: job j1\n", stderr: "" };
  };
  assert.equal(runGoDoor(["--to", "package", "--workspace", "app", "--commit", "abc"], io(spawn)), 0);
  assert.deepEqual(calls[0], ["/opt/gate/gate", "run", REPO, "--to", "package", "--commit", "abc", "--json", "--workspace", "app"]);
  assert.deepEqual(calls[1], ["/opt/gate/gate", "wait", "j1", "--timeout", String(WAIT_TIMEOUT_S)]);
  assert.ok(WAIT_TIMEOUT_S <= 55 * 60, "the wait stops inside G16's hour");
});

test("M12: a failed job is 1, a wait that runs out is 2 and cancels nothing, a queued answer with no job is 2", () => {
  const door = (waitStatus, runReply = { status: "queued", jobs: [{ job: "j1" }] }) => {
    const calls = [];
    const spawn = (cmd, args) => { calls.push(args[0]); return args[0] === "run" ? { status: 0, stdout: JSON.stringify(runReply), stderr: "" } : { status: waitStatus, stdout: "", stderr: "" }; };
    return { code: runGoDoor(["--to", "compile"], io(spawn)), calls };
  };
  assert.equal(door(1).code, 1);
  const late = door(4);
  assert.equal(late.code, 2);
  assert.ok(!late.calls.includes("cancel"));
  const empty = door(0, { status: "queued", jobs: [] });
  assert.equal(empty.code, 2);
  assert.deepEqual(empty.calls, ["run"]);
});

test("M12: a compile with no gate installed is 2 with nothing run, and never falls back to the old gate", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "compile"], { ...io(g.spawn, { PATH: "" }), exists: () => false }), 2);
  assert.equal(g.calls.length, 0);
});

test("#2245: a dispatched CI workflow is never reported as exit 0 pass", () => {
  const g = fakeGate(0, { status: "dispatched" });
  assert.equal(runGoDoor(["--to", "ci"], io(g.spawn)), 2);
});
