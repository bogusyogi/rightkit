// AA18 (stage-sidecar.mjs): the staging reuses this run's warm-up build of a sidecar instead of sending it to the broker again,
// and only while the built program is the one the warm-up recorded.
import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { SIDECAR_PREBUILT_ENV, reusablePrebuiltResults, savePrebuiltResults } from "./stage-sidecar.mjs";

function setup() {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "prebuilt-"));
  const appRoot = path.join(root, "app");
  const target = path.join(root, "target", "release");
  fs.mkdirSync(appRoot, { recursive: true });
  fs.mkdirSync(target, { recursive: true });
  const program = path.join(target, "pulse.exe");
  fs.writeFileSync(program, "binary one");
  const logs = [];
  const ctx = { appRoot, env: { [SIDECAR_PREBUILT_ENV]: path.join(root, "prebuilt") }, split: false, windows: true, target: { triple: "x86_64-pc-windows-msvc", arch: "x64" }, log: (line) => logs.push(line), fs };
  const entry = { index: 0, kind: "cargo-bin", name: "pulse", package: "pulse-core", bin: "pulse", profile: "release", features: [] };
  const plan = { entries: [entry] };
  const stdout = `${JSON.stringify({ reason: "compiler-artifact", target: { name: "pulse", kind: ["bin"] }, executable: program })}\n`;
  return { root, ctx, plan, entry, program, stdout, logs };
}

test("a finished warm-up build is kept and the staging reuses it without a second broker call", () => {
  const s = setup();
  assert.equal(savePrebuiltResults(s.plan, s.ctx, new Map([[0, { status: 0, stdout: s.stdout }]])), 1);
  const reused = reusablePrebuiltResults(s.plan, s.ctx);
  assert.equal(reused.size, 1);
  assert.equal(reused.get(0).status, 0);
  assert.match(s.logs.at(-1), /pulse comes from this run's warm-up build .* not sent to the broker again \(AA18\)/);
});

test("a changed program, a failed build or no results folder means the staging builds it", () => {
  const changed = setup();
  savePrebuiltResults(changed.plan, changed.ctx, new Map([[0, { status: 0, stdout: changed.stdout }]]));
  fs.writeFileSync(changed.program, "binary two");
  assert.equal(reusablePrebuiltResults(changed.plan, changed.ctx).size, 0);
  assert.match(changed.logs.at(-1), /does not match its program now; the staging builds it/);

  const failed = setup();
  assert.equal(savePrebuiltResults(failed.plan, failed.ctx, new Map([[0, { status: 101, stdout: "" }]])), 0);
  assert.equal(reusablePrebuiltResults(failed.plan, failed.ctx).size, 0);

  const none = setup();
  delete none.ctx.env[SIDECAR_PREBUILT_ENV];
  assert.equal(savePrebuiltResults(none.plan, none.ctx, new Map([[0, { status: 0, stdout: none.stdout }]])), 0);
  assert.equal(reusablePrebuiltResults(none.plan, none.ctx).size, 0);
});

test("a result is found only for the same build: other features are another key", () => {
  const s = setup();
  savePrebuiltResults(s.plan, s.ctx, new Map([[0, { status: 0, stdout: s.stdout }]]));
  const other = { entries: [{ ...s.entry, features: ["device-link"] }] };
  assert.equal(reusablePrebuiltResults(other, s.ctx).size, 0);
});

test("a carried build that names only its output directory is found there", () => {
  const s = setup();
  const outputDir = path.join(s.root, "target");
  const triple = path.join(outputDir, "x86_64-pc-windows-msvc", "release");
  fs.mkdirSync(triple, { recursive: true });
  fs.writeFileSync(path.join(triple, "pulse.exe"), "carried binary");
  assert.equal(savePrebuiltResults(s.plan, s.ctx, new Map([[0, { status: 0, stdout: "", outputDir }]])), 1);
  assert.equal(reusablePrebuiltResults(s.plan, s.ctx).get(0).outputDir, outputDir);
});
