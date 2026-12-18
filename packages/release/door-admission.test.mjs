// bogusyogi/orthic#36 RK-03: a release command is admitted by the gate's `gate stored` answer for the exact current commit, not by a run record.
// The gate is a stand-in handed in through managedGate and spawn (never RK_GATE); git is a stand-in `run`; no process starts, nothing is compiled.
import test from "node:test";
import assert from "node:assert/strict";
import { GATE_COMMIT } from "./gate/gate-pin.mjs";
import { doorRefusal } from "./door.mjs";
import { readGateStored } from "./gate-release-admission.mjs";
import { webBuildDoorRefusal } from "./web-build.mjs";
import { requireEngineDoor } from "./local-publish.mjs";

const HEAD = "a".repeat(40); const OTHER = "b".repeat(40);
const git = ({ head = HEAD, dirty = "", top = "/repo" } = {}) => (cmd, args) => {
  const key = args.join(" ");
  if (key === "rev-parse --show-toplevel") return top ? { status: 0, stdout: `${top}\n` } : { status: 128, stdout: "" };
  if (key === "rev-parse HEAD") return { status: 0, stdout: `${head}\n` };
  if (key.startsWith("status --porcelain")) return { status: 0, stdout: dirty };
  return { status: 1, stdout: "" };
};
const reply = (over = {}) => ({ build_digest: "b".repeat(64), test_digest: "c".repeat(64), tests_status: "pass", class_a: "pass", commit: HEAD, to: "build", workspaces: { app: { not_stored: [], stored: [] } }, ...over });
const built = (to = "build") => reply({ to, workspaces: { app: { not_stored: [], stored: [
  { step: "build", folder: process.cwd(), sha256: { "app.bin": "d".repeat(64) } },
] } } });
const gateAnswering = (stdout, { status = 0, pinned = GATE_COMMIT, calls = [] } = {}) => ({
  managedGate: () => ({ gate: "gate" }), readFile: () => Buffer.from("gate"),
  spawn: (file, argv) => { if (argv[0] === "version") return { status: 0, stdout: `simple-gate 0.6.5 ${pinned}\n`, stderr: "" }; calls.push(argv); return { status, stdout: JSON.stringify(stdout) }; },
});
const ask = (over, gate, stage = "compile") => doorRefusal({ cwd: "/repo", command: "right-release web-build", stage, run: git(over), ...gate });

test("a clean tree at the commit the gate stored at a sufficient stage is admitted, and the gate is asked for `stored` only", () => {
  const calls = [];
  assert.equal(ask({}, gateAnswering(built(), { calls })), null);
  assert.equal(calls.length, 1);
  assert.deepEqual(calls[0].slice(0, 1).concat(calls[0].slice(2)), ["stored", "--commit", HEAD, "--to", "build"]);
  assert.equal(ask({}, gateAnswering(built("package"))), null, "a stronger stage is enough");
});

test("stored stage comparisons use RustRight's check, build, package order", () => {
  for (const stage of ["preflight", "check"]) {
    const calls = [];
    assert.equal(ask({}, gateAnswering(reply({ to: "check" }), { calls }), stage), null);
    assert.deepEqual(calls[0].slice(-2), ["--to", "preflight"]);
    assert.equal(ask({}, gateAnswering(reply()), stage), null);
  }
  for (const to of ["check", "ci", "ci-only", "unknown", null]) {
    assert.match(ask({}, gateAnswering(built(to))), /not "compile" or a stronger one/);
  }
  assert.match(ask({}, gateAnswering(reply()), "package"), /not "package"/);
});

test("a dirty tracked tree, another commit, a weaker stage, a failed Class A, no stored record and a wrong pin each refuse with a sentence naming rightkit-gate --to", () => {
  const refusals = [
    ask({ dirty: " M src/a.rs\n" }, gateAnswering(reply())),
    ask({}, gateAnswering(reply({ commit: OTHER }))),
    ask({}, gateAnswering(reply({ to: "check" }))),
    ask({}, gateAnswering(reply({ class_a: "fail" }), { status: 1 })),
    ask({}, { managedGate: () => ({ gate: null, problem: "the managed gate is not installed on this host" }), spawn: () => { throw new Error("must not start a process"); } }),
    ask({}, gateAnswering(reply(), { pinned: `${GATE_COMMIT} with changes not committed` })),
    ask({ top: null }, gateAnswering(reply())),
  ];
  for (const r of refusals) { assert.equal(typeof r, "string"); assert.match(r, /rightkit-gate --to compile/); }
  assert.match(refusals[0], /uncommitted/);
  assert.match(refusals[2], /"check", not "compile" or a stronger one/);
  assert.match(refusals[5], /not the pinned one/);
});

test("the stage a command needs is the one it asks for: web-build check, package for publish --local; RK_GATE_RUN admits nothing", () => {
  const seen = [];
  const readStored = (o) => { seen.push(o.to); return { ok: true, problems: [], entries: [] }; };
  assert.equal(webBuildDoorRefusal({ appRoot: "/repo", env: { RK_GATE_RUN: "0".repeat(32) }, spawnSyncFn: git(), requireDoor: (o) => doorRefusal({ ...o, readStored }) }), null);
  const hex = (args) => (args[0] === "rev-parse" && args[1] === "HEAD" ? HEAD : "/repo/.git");
  assert.deepEqual(seen, ["preflight"]);
  assert.throws(() => requireEngineDoor({ workspaceRoot: "/repo" }, { git: hex, doorRefusal: (o) => { seen.push(o.stage); return "refused: have `right-release` run the gate's package stage"; } }), /right-release. run the gate's package stage/);
  assert.deepEqual(seen, ["preflight", "package"]);
});

test("an env record alone no longer admits: with no gate answer the command refuses", () => {
  const r = doorRefusal({ cwd: "/repo", env: { RK_GATE_RUN: "0".repeat(32) }, command: "x", stage: "package", run: git(), managedGate: () => ({ gate: null, problem: "the managed gate is not installed on this host" }) });
  assert.match(r, /have `right-release` run the gate's package stage for this commit first/);
  assert.doesNotMatch(r, /rightkit-gate --to package/);
});

test("readGateStored keeps asking for package by default and still demands a stored output there", () => {
  const got = readGateStored({ commit: HEAD, repo: "/repo", ...gateAnswering(reply({ to: "package" })) });
  assert.equal(got.ok, false);
  assert.match(got.problems.join(" "), /no stored output/);
});

test("a stage label with no stored output proves preflight alone", () => {
  assert.equal(ask({}, gateAnswering(reply({ to: "check" })), "preflight"), null);
  assert.match(ask({}, gateAnswering(reply())), /no stored output/);
  assert.match(ask({}, gateAnswering(reply({ to: "package" })), "package"), /no stored output/);
});

test("an invalid workspace cannot silently widen admission to the whole commit", () => {
  for (const workspace of ["", " ", [], false]) {
    const calls = [];
    const result = readGateStored({ commit: HEAD, workspace, ...gateAnswering(built("package"), { calls }) });
    assert.equal(result.ok, false);
    assert.deepEqual(calls, []);
  }
});
