import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { gateScanRecord, gatePackUnit } from "../local-qualify.mjs";

const C = "c".repeat(40);
function fixture(t, owner) {
  const home = fs.mkdtempSync(path.join(os.tmpdir(), "rk-q6-"));
  const root = path.join(home, "rightkit");
  fs.mkdirSync(path.join(root, "crates", "fx"), { recursive: true });
  fs.writeFileSync(path.join(root, "crates", "fx", "Cargo.lock"), "lock\n");
  fs.mkdirSync(path.join(home, "gate-home", "owner"), { recursive: true });
  if (owner) fs.writeFileSync(path.join(home, "gate-home", "owner", "rightkit.json"), JSON.stringify(owner));
  t.after(() => fs.rmSync(home, { recursive: true, force: true }));
  return { root, env: { GATE_HOME: path.join(home, "gate-home") } };
}
const list = { env: [], setup: [], fingerprints: [], checks: [{ id: "app-rules", cmd: "RK_REPOSITORY_NAME=rightkit node /rk/cli.mjs scan app-rules" }], workspaces: [] };
const carried = [{ id: "app-rules", class: "A", check: "app-rules" }, { id: "clippy:fx:0", class: "B", workspace: "root", cmds: ["cargo clippy -p fx"] }];
const planned = [{ id: "app-rules", class: "A" }, { id: "clippy:fx:0", class: "B" }, { id: "doc:other", class: "B" }];
const modules = { observeToolVersions: () => ({}), buildLocalScanRecord: (x) => x };
const gate = { name: "rustright-gate", client: "/g", sha256: "0".repeat(64) };
const deps = (env, over = {}) => ({ env, platform: "linux", git: () => "a\0b\0", generateSteps: (root, o) => { assert.equal(o.runner, "node /rk/cli.mjs"); return { list, carried, planned }; }, runGateBuild: () => ({ reply: { class_a: { status: "pass", checks: [{ id: "app-rules", status: "pass" }] } }, results: [{ workspace: "root", result: { steps: [{ cmd: "cargo clippy -p fx", status: "pass" }] } }] }), ...over });

test("step 6: qualification reads the gate's answer for every row the owner's list carries", async (t) => {
  const { root, env } = fixture(t, list);
  const record = await gateScanRecord({ root, commit: C, crates: ["fx"], gate, deps: deps(env), log: () => {}, modules });
  assert.equal(record.result.ok, true);
  assert.deepEqual(record.planned.map((r) => r.id), ["app-rules", "clippy:fx:0"]);
  assert.deepEqual(record.result.scans.map((s) => s.status), ["pass", "pass"]);
});

test("step 6 (orthic#34 B): qualification asks the gate up to its package stage, and a failed verified pack stays out of the commit's record", async (t) => {
  const { root, env } = fixture(t, list);
  const withPacks = [...carried, { id: "package:fx", class: "B", workspace: "root", cmds: ["cargo package --locked -p fx"] }, { id: "package:fy", class: "B", workspace: "root", cmds: ["cargo package --locked -p fy"] }];
  const asked = [];
  const record = await gateScanRecord({ root, commit: C, crates: ["fx"], gate, log: () => {}, modules, deps: deps(env, {
    generateSteps: () => ({ list, carried: withPacks, planned }),
    runGateBuild: (o) => { asked.push(o.to); return { reply: { class_a: { status: "pass", checks: [{ id: "app-rules", status: "pass" }] } }, results: [{ workspace: "root", result: { steps: [{ cmd: "cargo clippy -p fx", status: "pass" }, { cmd: "cargo package --locked -p fx", status: "cached" }, { cmd: "cargo package --locked -p fy", status: "fail" }] } }] }; },
  }) });
  assert.deepEqual(asked, ["package"]);
  assert.equal(record.result.ok, true, "fy waiting on an unpublished dependency does not stop fx's qualification");
  assert.deepEqual(record.result.scans.map((s) => s.id), ["app-rules", "clippy:fx:0"]);
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-pack-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const run = (cmd, args, o) => { fs.mkdirSync(path.join(o.env.CARGO_TARGET_DIR, "package"), { recursive: true }); fs.writeFileSync(path.join(o.env.CARGO_TARGET_DIR, "package", "f-1.crate"), "crate"); return { status: 0 }; };
  const scans = { scans: [{ id: "clippy:fx:0", class: "B", status: "pass" }, { id: "clippy:fy:0", class: "B", status: "pass" }] };
  const packed = new Map([["fx", "pass"], ["fy", "fail"]]);
  assert.equal((await gatePackUnit({ root: dir, commit: C, unit: { name: "fx", version: "1" }, bundle: path.join(dir, "x"), file: "f-1.crate", scans, run, packed, runsHere: true })).status, 0, "a reused verified pack counts as passed");
  assert.equal((await gatePackUnit({ root: dir, commit: C, unit: { name: "fy", version: "1" }, bundle: path.join(dir, "y"), file: "f-1.crate", scans, run, packed, runsHere: true })).status, 1);
});

test("step 6: an owner list that is not this commit's step list, a missing list or no GATE_HOME is refused", async (t) => {
  const { root, env } = fixture(t, { ...list, checks: [...list.checks, { id: "extra", cmd: "x" }] });
  await assert.rejects(gateScanRecord({ root, commit: C, crates: ["fx"], gate, deps: deps(env), log: () => {}, modules }), /is not this commit's step list/);
  const bare = fixture(t, null);
  await assert.rejects(gateScanRecord({ root: bare.root, commit: C, crates: ["fx"], gate, deps: deps(bare.env), log: () => {}, modules }), /no owner step list .* and no readable gate\.json/);
  await assert.rejects(gateScanRecord({ root, commit: C, crates: ["fx"], gate, deps: deps({}), log: () => {}, modules }), /GATE_HOME is not set/);
  await assert.rejects(gateScanRecord({ root, commit: C, crates: ["fx"], gate, deps: deps(env, { generateSteps: () => ({ list: { ...list, checks: [...list.checks, { id: "extra", cmd: "x" }] }, carried, planned }), runGateBuild: () => ({ error: "down" }) }), log: () => {}, modules }), /did not answer/);
});

test("step 6 (G10): with no owner list, the commit's gate.json is the list", async (t) => {
  const { root, env } = fixture(t, null);
  const git = (args) => (args[0] === "show" && args[1] === `${C}:gate.json` ? JSON.stringify(list) : "a\0b\0");
  const record = await gateScanRecord({ root, commit: C, crates: ["fx"], gate, deps: deps(env, { git }), log: () => {}, modules });
  assert.equal(record.result.ok, true);
});

test("step 6: a unit is packed without compiling, only when every gate row for it passed, and its evidence names those rows", async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-pack-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const unit = { name: "fx", version: "1.0.0" }; const file = "fx-1.0.0.crate"; const bundle = path.join(dir, "fx");
  const calls = [];
  const run = (cmd, args, o) => { calls.push([cmd, ...args]); fs.mkdirSync(path.join(o.env.CARGO_TARGET_DIR, "package"), { recursive: true }); fs.writeFileSync(path.join(o.env.CARGO_TARGET_DIR, "package", file), "crate"); return { status: 0 }; };
  const scans = { scans: [{ id: "clippy:fx:0", class: "B", status: "pass" }, { id: "test:rust:fx:0", class: "B", status: "pass" }, { id: "clippy:fxy:0", class: "B", status: "fail" }] };
  const packed = new Map([["fx", "pass"]]);
  const r = await gatePackUnit({ root: dir, commit: C, unit, bundle, file, scans, run, packed, runsHere: true });
  assert.equal(r.status, 0);
  assert.deepEqual(calls[0], ["cargo", "package", "-p", "fx", "--locked", "--no-verify"]);
  const ev = JSON.parse(fs.readFileSync(path.join(bundle, "gate.json"), "utf8"));
  assert.equal(ev.commit, C); assert.equal(ev.runs[0].passed, 1); assert.deepEqual(ev.runs[0].steps, ["clippy:fx:0", "test:rust:fx:0", "package:fx"]);
  assert.equal(ev.verifiedPack, "package:fx");
  assert.ok(fs.existsSync(path.join(bundle, file)));
  const bad = await gatePackUnit({ root: dir, commit: C, unit, bundle: path.join(dir, "b2"), file, scans: { scans: [{ id: "test:rust:fx:0", class: "B", status: "fail" }] }, run, packed, runsHere: true });
  assert.equal(bad.status, 1); assert.match(bad.stderr, /did not pass test:rust:fx:0/);
  const none = await gatePackUnit({ root: dir, commit: C, unit: { name: "zz", version: "1" }, bundle: path.join(dir, "b3"), file, scans, run, packed, runsHere: true });
  assert.equal(none.status, 1); assert.match(none.stderr, /not built through the gate/);
});

test("step 6 (orthic#34 B): a crate is packed only after the gate's verify build of its pack passed on a host it builds on", async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-pack-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const unit = { name: "fx", version: "1.0.0" }; const file = "fx-1.0.0.crate";
  const calls = [];
  const run = (cmd, args, o) => { calls.push([cmd, ...args]); fs.mkdirSync(path.join(o.env.CARGO_TARGET_DIR, "package"), { recursive: true }); fs.writeFileSync(path.join(o.env.CARGO_TARGET_DIR, "package", file), "crate"); return { status: 0 }; };
  const scans = { scans: [{ id: "clippy:fx:0", class: "B", status: "pass" }] };
  const failed = await gatePackUnit({ root: dir, commit: C, unit, bundle: path.join(dir, "a"), file, scans, run, packed: new Map([["fx", "fail"]]), runsHere: true });
  assert.equal(failed.status, 1); assert.match(failed.stderr, /did not verify the pack of fx \(package:fx: fail\).*may not be published yet/);
  const notRun = await gatePackUnit({ root: dir, commit: C, unit, bundle: path.join(dir, "b"), file, scans, run, packed: new Map([["fx", "not-run"]]), runsHere: true });
  assert.equal(notRun.status, 1); assert.match(notRun.stderr, /package:fx: not-run/);
  const unlisted = await gatePackUnit({ root: dir, commit: C, unit, bundle: path.join(dir, "c"), file, scans, run, packed: new Map(), runsHere: true });
  assert.equal(unlisted.status, 1); assert.match(unlisted.stderr, /has no verified pack of fx/);
  assert.equal(calls.length, 0, "nothing is packed when the verify build did not pass");
  const elsewhere = await gatePackUnit({ root: dir, commit: C, unit, bundle: path.join(dir, "d"), file, scans, run, packed: new Map(), runsHere: false });
  assert.equal(elsewhere.status, 0, "a crate that does not build on this host is verified on its own hosts");
  assert.match(JSON.parse(fs.readFileSync(path.join(dir, "d", "gate.json"), "utf8")).verifiedPack, /its own hosts verify it/);
});
