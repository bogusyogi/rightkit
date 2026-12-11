import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { runGoDoor, wantsGoGate, locateGate, SWITCHED_STAGES, UNIT_SWITCHED_STAGES, UNIT_WAIT_S } from "./go-door.mjs";

const REPO = path.resolve("/repo");

const quiet = () => {};
const fakeGate = (status, reply) => {
  const calls = [];
  const spawn = (cmd, args) => { calls.push([cmd, ...args]); return { status, stdout: reply === undefined ? "" : JSON.stringify(reply), stderr: "" }; };
  return { spawn, calls };
};
const io = (spawn, env = { RK_GATE: "/opt/gate/gate", PATH: "" }) => ({ cwd: REPO, env, spawn, exists: () => true, out: quiet, err: quiet });

test("step 3: only --to check is switched; compile and package still run the old gate", () => {
  assert.deepEqual(SWITCHED_STAGES, ["check"]);
  assert.equal(wantsGoGate(["--to", "check"]), "check");
  assert.equal(wantsGoGate(["--to=check"]), "check");
  assert.equal(wantsGoGate(["--to", "compile"]), null);
  assert.equal(wantsGoGate(["--to", "package"]), null);
  assert.equal(wantsGoGate(["check", "--commit", "abc"]), null);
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

// orthic#36 proposal 77: a compile that names one crate goes to that crate's workspace in the RustRight gate.
test("77: --to compile --unit cargo:<name> is switched; a unit-less compile, an npm unit and package still run the old gate", () => {
  assert.deepEqual(UNIT_SWITCHED_STAGES, ["compile"]);
  assert.equal(wantsGoGate(["--to", "compile", "--unit", "cargo:rightkit-repo-graph"]), "compile");
  assert.equal(wantsGoGate(["--to=compile", "--unit=cargo:x"]), "compile");
  assert.equal(wantsGoGate(["--to", "compile"]), null);
  assert.equal(wantsGoGate(["--to", "compile", "--unit", "npm:@rightkit/ci"]), null);
  assert.equal(wantsGoGate(["--to", "package", "--unit", "cargo:x"]), null);
});

test("77: the door maps --unit cargo:x to gate run --to build --workspace crate-x, then waits for the queued jobs", () => {
  const calls = [];
  const spawn = (cmd, args) => {
    calls.push([cmd, ...args]);
    if (args[0] === "run") return { status: 0, stdout: JSON.stringify({ status: "queued", jobs: [{ job: "j1", workspace: "crate-x", new: true }] }), stderr: "" };
    return { status: 0, stdout: "pass: job j1\n", stderr: "" };
  };
  assert.equal(runGoDoor(["--to", "compile", "--unit", "cargo:x", "--commit", "abc"], io(spawn)), 0);
  assert.deepEqual(calls[0], ["/opt/gate/gate", "run", REPO, "--to", "build", "--commit", "abc", "--json", "--workspace", "crate-x"]);
  assert.deepEqual(calls[1], ["/opt/gate/gate", "wait", "j1", "--timeout", String(UNIT_WAIT_S)]);
  assert.ok(UNIT_WAIT_S <= 50 * 60, "the wait stops inside G16's hour");
});

test("77: a failed job is 1, a wait that runs out is 2 and cancels nothing, a queued answer with no job is 2", () => {
  const door = (waitStatus, runReply = { status: "queued", jobs: [{ job: "j1" }] }) => {
    const calls = [];
    const spawn = (cmd, args) => { calls.push(args[0]); return args[0] === "run" ? { status: 0, stdout: JSON.stringify(runReply), stderr: "" } : { status: waitStatus, stdout: "", stderr: "" }; };
    return { code: runGoDoor(["--to", "compile", "--unit", "cargo:x"], io(spawn)), calls };
  };
  assert.equal(door(1).code, 1);
  const late = door(4);
  assert.equal(late.code, 2);
  assert.ok(!late.calls.includes("cancel"));
  const empty = door(0, { status: "queued", jobs: [] });
  assert.equal(empty.code, 2);
  assert.deepEqual(empty.calls, ["run"]);
});

test("77: a unit compile with no gate installed is 2 with nothing run, and never falls back to the old gate", () => {
  const g = fakeGate(0, { status: "pass" });
  assert.equal(runGoDoor(["--to", "compile", "--unit", "cargo:x"], { ...io(g.spawn, { PATH: "" }), exists: () => false }), 2);
  assert.equal(g.calls.length, 0);
});
