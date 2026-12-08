import test from "node:test";
import assert from "node:assert/strict";
import path from "node:path";
import { runGoDoor, wantsGoGate, locateGate, SWITCHED_STAGES } from "./go-door.mjs";

const REPO = path.resolve("/repo");

const quiet = () => {};
const fakeGate = (status, reply) => {
  const calls = [];
  const spawn = (cmd, args) => { calls.push([cmd, ...args]); return { status, stdout: reply === undefined ? "" : JSON.stringify(reply), stderr: "" }; };
  return { spawn, calls };
};
const io = (spawn, env = { RK_GATE: "/opt/gate/gate", PATH: "" }) => ({ cwd: REPO, env, spawn, exists: () => true, out: quiet, err: quiet });

test("step 5: --to check, --to compile and --to package are switched", () => {
  assert.deepEqual(SWITCHED_STAGES, ["check", "compile", "package"]);
  assert.equal(wantsGoGate(["--to", "check"]), "check");
  assert.equal(wantsGoGate(["--to=check"]), "check");
  assert.equal(wantsGoGate(["--to", "compile"]), "compile");
  assert.equal(wantsGoGate(["--to", "package"]), "package");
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

test("step 4: --to compile asks for the gate's build stage; a queued answer waits for every named job", () => {
  const calls = [];
  const spawn = (cmd, args) => {
    calls.push(args);
    if (args[0] === "run") return { status: 0, stdout: JSON.stringify({ status: "queued", jobs: [{ job: "j1" }, { job: "j2" }] }), stderr: "" };
    return { status: calls.length === 2 ? 0 : 1, stdout: "", stderr: "" };
  };
  assert.equal(runGoDoor(["--to", "compile"], io(spawn)), 0);
  assert.deepEqual(calls[0].slice(0, 4), ["run", REPO, "--to", "build"]);
  assert.deepEqual(calls[1].slice(0, 3), ["wait", "j1", "j2"]);
  const failing = (cmd, args) => (args[0] === "run" ? { status: 0, stdout: JSON.stringify({ status: "queued", jobs: [{ job: "j" }] }), stderr: "" } : { status: 1, stdout: "", stderr: "" });
  assert.equal(runGoDoor(["--to", "compile"], io(failing)), 1);
  const none = (cmd, args) => ({ status: 0, stdout: JSON.stringify({ status: "queued", jobs: [] }), stderr: "" });
  assert.equal(runGoDoor(["--to", "compile"], io(none)), 2);
  const hosted = fakeGate(1, { status: "queued", final: "fail", results: [{ status: "fail" }] });
  assert.equal(runGoDoor(["--to", "compile"], io(hosted.spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/h" })), 1);
  assert.equal(hosted.calls[0][1], "ci");
  const hostedPass = fakeGate(0, { status: "queued", final: "pass", results: [{ status: "pass" }] });
  assert.equal(runGoDoor(["--to", "compile"], io(hostedPass.spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/h" })), 0);
  assert.equal(hostedPass.calls.length, 1, "gate ci waited itself: no gate wait");
});

test("step 4: a failed compile names each failing step with its log, and RK_GATE_REPLY keeps the gate's own answer", async () => {
  const fs = await import("node:fs");
  const os = await import("node:os");
  const keep = path.join(fs.mkdtempSync(path.join(os.tmpdir(), "rk-door-")), "reply.json");
  const reply = { final: "fail", results: [{ status: "fail", steps: [{ id: "192-b-192", status: "fail", log: "/h/jobs/j/192-b-192.log" }, { id: "193", status: "pass" }] }] };
  const g = fakeGate(1, reply);
  const said = [];
  const code = runGoDoor(["--to", "compile"], { ...io(g.spawn, { RK_GATE: "/g", GITHUB_ACTIONS: "true", GATE_HOME: "/h", RK_GATE_REPLY: keep }), err: (l) => said.push(l) });
  assert.equal(code, 1);
  assert.match(said.join("\n"), /192-b-192 \(log \/h\/jobs\/j\/192-b-192\.log\)/);
  assert.doesNotMatch(said.join("\n"), /\b193\b/);
  assert.deepEqual(JSON.parse(fs.readFileSync(keep, "utf8")), reply);
});

test("step 5: --to package asks for the gate's package stage, and a queued answer waits for every named job", () => {
  const calls = [];
  const spawn = (cmd, args) => {
    calls.push(args);
    if (args[0] === "run") return { status: 0, stdout: JSON.stringify({ status: "queued", jobs: [{ job: "j1" }] }), stderr: "" };
    return { status: 0, stdout: "", stderr: "" };
  };
  assert.equal(runGoDoor(["--to", "package", "--platform", "mac"], io(spawn)), 0);
  assert.deepEqual(calls[0].slice(0, 4), ["run", REPO, "--to", "package"]);
  assert.deepEqual(calls[1].slice(0, 2), ["wait", "j1"]);
});
