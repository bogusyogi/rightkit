import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { gateScanRecord } from "../local-qualify.mjs";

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
  await assert.rejects(gateScanRecord({ root: bare.root, commit: C, crates: ["fx"], gate, deps: deps(bare.env), log: () => {}, modules }), /cannot be read/);
  await assert.rejects(gateScanRecord({ root, commit: C, crates: ["fx"], gate, deps: deps({}), log: () => {}, modules }), /GATE_HOME is not set/);
  await assert.rejects(gateScanRecord({ root, commit: C, crates: ["fx"], gate, deps: deps(env, { generateSteps: () => ({ list: { ...list, checks: [...list.checks, { id: "extra", cmd: "x" }] }, carried, planned }), runGateBuild: () => ({ error: "down" }) }), log: () => {}, modules }), /did not answer/);
});
