import test from "node:test";
import assert from "node:assert/strict";
import { gateScanResult, runGateBuild } from "./gate-qualify.mjs";

const carried = [
  { id: "rustfmt", class: "A", check: "rustfmt" },
  { id: "changelog-version:fx", class: "A", check: "changelog-version:fx" },
  { id: "clippy:fx:0", class: "B", workspace: "root", cmds: ["cargo clippy -p fx"] },
  { id: "test:rust:fx:0", class: "B", workspace: "root", cmds: ["cargo test -p fx --no-run", "cargo test -p fx"] },
];
const passing = { class_a: { status: "pass", checks: [{ id: "rustfmt", status: "cached" }, { id: "changelog-version:fx", status: "pass" }] } };
const steps = (over = {}) => [{ workspace: "root", result: { status: "pass", steps: [
  { cmd: "cargo clippy -p fx", status: "pass" }, { cmd: "cargo test -p fx --no-run", status: "cached" }, { cmd: "cargo test -p fx", status: over.test ?? "pass" },
] } }];

test("step 6: every planned row takes the ending the gate gave its check or its steps", () => {
  const r = gateScanResult({ carried, reply: passing, results: steps() });
  assert.equal(r.ok, true); assert.equal(r.complete, true);
  assert.deepEqual(r.scans.map((s) => s.status), ["pass", "pass", "pass", "pass"]);
  assert.equal(r.scans[3].command, "cargo test -p fx --no-run && cargo test -p fx");
});

test("step 6: a failed step, a missing step or a failed Class A is never a pass", () => {
  assert.equal(gateScanResult({ carried, reply: passing, results: steps({ test: "fail" }) }).scans[3].status, "fail");
  const missing = gateScanResult({ carried, reply: passing, results: [] });
  assert.equal(missing.complete, false); assert.equal(missing.ok, false);
  assert.equal(missing.scans[2].status, "not-run");
  const classA = gateScanResult({ carried, reply: { class_a: { status: "fail", checks: [{ id: "rustfmt", status: "fail" }] } }, results: steps() });
  assert.equal(classA.ok, false); assert.equal(classA.scans[0].status, "fail"); assert.equal(classA.scans[1].status, "not-run");
});

test("step 6: a workspace the gate reused whole counts as passed, and the gate is asked for the build stage and waited on", () => {
  const r = gateScanResult({ carried, reply: { ...passing, cached: ["root"] }, results: [] });
  assert.equal(r.ok, true);
  const calls = [];
  const spawn = (cmd, args) => { calls.push(args); if (args[0] === "run") return { status: 0, stdout: JSON.stringify({ commit: "c".repeat(40), class_a: passing.class_a, jobs: [{ job: "j1", workspace: "root" }] }) }; if (args[0] === "status") return { status: 0, stdout: JSON.stringify({ status: "pass", steps: [] }) }; return { status: 0, stdout: "" }; };
  const got = runGateBuild({ gate: "/g", repo: "/r", commit: "c".repeat(40), spawn });
  assert.deepEqual(calls.map((a) => a[0]), ["run", "wait", "status"]);
  assert.deepEqual(calls[0].slice(0, 4), ["run", "/r", "--to", "build"]);
  assert.equal(got.results[0].workspace, "root");
  assert.match(runGateBuild({ gate: "/g", repo: "/r", commit: "d".repeat(40), spawn }).error, /answered for/);
});
