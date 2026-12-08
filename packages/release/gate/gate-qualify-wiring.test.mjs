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
  const r = await gatePackUnit({ root: dir, commit: C, unit, bundle, file, scans, run });
  assert.equal(r.status, 0);
  assert.deepEqual(calls[0], ["cargo", "package", "-p", "fx", "--locked", "--no-verify"]);
  const ev = JSON.parse(fs.readFileSync(path.join(bundle, "gate.json"), "utf8"));
  assert.equal(ev.commit, C); assert.equal(ev.runs[0].passed, 1); assert.deepEqual(ev.runs[0].steps, ["clippy:fx:0", "test:rust:fx:0"]);
  assert.ok(fs.existsSync(path.join(bundle, file)));
  const bad = await gatePackUnit({ root: dir, commit: C, unit, bundle: path.join(dir, "b2"), file, scans: { scans: [{ id: "test:rust:fx:0", class: "B", status: "fail" }] }, run });
  assert.equal(bad.status, 1); assert.match(bad.stderr, /did not pass test:rust:fx:0/);
  const none = await gatePackUnit({ root: dir, commit: C, unit: { name: "zz", version: "1" }, bundle: path.join(dir, "b3"), file, scans, run });
  assert.equal(none.status, 1); assert.match(none.stderr, /not built through the gate/);
});
