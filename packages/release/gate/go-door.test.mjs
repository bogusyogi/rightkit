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

// Proposal 22 (bogusyogi/orthic#36): a hosted Class A of 16 to 24 minutes logged only "pass", so its time could not be
// attributed. The door now prints the gate's counts, every setup step and check that ran with its seconds (slowest
// first), and a failed check's last lines with any line that matches a secret pattern withheld.
// Not credentials: test vectors for the withheld-line rule, put together at run time so the source holds no literal token or
// key for the repository's own secret scan to find.
const FAKE_TOKEN = ["ghp", "abcdefghijklmnopqrstuvwxyz0123"].join("_");
const FAKE_KEY_HEAD = ["-----BEGIN", "PRIVATE", "KEY-----"].join(" ");

test("door: Class A prints counts, ran rows slowest first, and a failed check's sanitised tail", () => {
  const lines = [];
  const reply = { status: "class-a-failed", class_a: { seconds: 962.4, counts: { total: 4, cached: 1, ran: 3, failed: 1 },
    setup: [{ name: "pnpm install", status: "pass", seconds: 40.25 }, { name: "cargo fetch", status: "cached" }],
    checks: [{ id: "clippy", status: "cached" }, { id: "cargo-deny:root", status: "pass", seconds: 310.1 },
      { id: "rustfmt", status: "fail", seconds: 2, log: "/runner/l", tail: `Diff in src/x.rs\nGH_TOKEN=${FAKE_TOKEN}\n${FAKE_KEY_HEAD}\nAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\n` }] } };
  const spawn = () => ({ status: 1, stdout: JSON.stringify(reply), stderr: "" });
  assert.equal(runGoDoor(["--to", "check"], { ...io(spawn), out: (l) => lines.push(l), err: (l) => lines.push(l) }), 1);
  const at = (text) => lines.findIndex((l) => l.includes(text));
  assert.ok(lines.includes("rightkit-gate: Class A: 4 checks, 1 cached, 3 ran, 1 failed (962.4 s)"));
  assert.ok(at("check cargo-deny:root: pass 310.1 s") < at("setup pnpm install: pass 40.3 s") && at("setup pnpm install") < at("check rustfmt: fail 2.0 s"), "slowest first");
  assert.equal(at("clippy"), -1, "cached checks are counted, not listed");
  assert.equal(at("cargo fetch"), -1);
  assert.ok(at("    Diff in src/x.rs") > at("last lines of rustfmt:"));
  assert.ok(!lines.some((l) => l.includes("ghp_")), "a token line is withheld");
  assert.ok(lines.filter((l) => l.includes("[line withheld")).length >= 1);
});

test("door: a pass prints the counts and the slowest ran checks too", () => {
  const lines = [];
  const spawn = () => ({ status: 0, stdout: JSON.stringify({ status: "pass", class_a: { seconds: 3.1, counts: { total: 2, cached: 1, ran: 1, failed: 0 }, checks: [{ id: "a", status: "cached" }, { id: "b", status: "pass", seconds: 3 }] } }), stderr: "" });
  assert.equal(runGoDoor(["--to", "check"], { ...io(spawn), out: (l) => lines.push(l) }), 0);
  assert.deepEqual(lines, ["rightkit-gate: Class A: 2 checks, 1 cached, 1 ran, 0 failed (3.1 s)", "  check b: pass 3.0 s", "rightkit-gate: --to check: pass (RustRight gate, check)"]);
});
