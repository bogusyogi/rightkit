// NN09: a sidecar build split for feature unification is recorded with its reason and argv (Pulse Tier 1 t8: run-pulse was sent
// alone because pulse-sys resolves without windows-api alone and with it beside pulse-core and pulse-gateway; the reason was only
// on the warm-up's stderr, so the run's measurement saw a split with no reason).
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import * as gate from "./bin/rightkit-gate.mjs";
import { cargoBinGroups } from "./stage-sidecar.mjs";

test("NN09: the warm-up's splits reach the gate log and the run's split record", () => {
  assert.equal(typeof gate.recordSidecarSplits, "function", "the gate records warm-up splits");
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "nn09-"));
  const out = [];
  const stdout = JSON.stringify({ prebuildOnly: true, submitted: 2, splits: [{ name: "run-pulse", package: "pulse-plugin-launcher", argv: ["build", "--profile", "release", "--locked", "-p", "pulse-plugin-launcher", "--bin", "run-pulse"], reason: "feature unification: pulse-sys v0.1.0 resolves to [] alone and [windows-api] in the group" }] });
  const got = gate.recordSidecarSplits({ o: { out: (l) => out.push(l), env: { RIGHTKIT_SCRATCH_ROOT: dir }, platform: process.platform }, stage: "compile", config: "right-release.config.mjs", commit: "318eff35d", stdout, now: () => "2026-12-03T04:50:04.227Z" });
  assert.equal(got.length, 1);
  assert.match(out.join("\n"), /NN09 split \(reasoned\): run-pulse builds alone: feature unification: pulse-sys/);
  const rows = fs.readFileSync(path.join(dir, "rightkit-nn09-splits", "splits.jsonl"), "utf8").trim().split("\n").map((l) => JSON.parse(l));
  assert.deepEqual(rows[0].argv.slice(-3), ["pulse-plugin-launcher", "--bin", "run-pulse"]);
  assert.equal(rows[0].commit, "318eff35d");
  assert.deepEqual(gate.recordSidecarSplits({ o: { out: () => {}, env: { RIGHTKIT_SCRATCH_ROOT: dir } }, stage: "compile", config: "c", commit: "x", stdout: "not json" }), []);
});

test("NN09: a feature split is kept on the context with its reason", () => {
  const entries = [0, 1, 2].map((index) => ({ index, kind: "cargo-bin", name: ["pulse", "pulse-gateway", "run-pulse"][index], package: ["pulse-core", "pulse-gateway", "pulse-plugin-launcher"][index], bin: ["pulse", "pulse-gateway", "run-pulse"][index], features: [] }));
  const trees = {
    "pulse-core": "pulse-sys v0.1.0|windows-api\n", "pulse-gateway": "pulse-sys v0.1.0|windows-api\n", "pulse-plugin-launcher": "pulse-sys v0.1.0|\n",
  };
  const ctx = {
    appRoot: path.resolve("/app"), target: { triple: "x86_64-pc-windows-msvc", os: "windows", arch: "x86_64" }, env: {}, warn: () => {}, log: () => {},
    cargoTree: (_root, args) => {
      const ps = args.flatMap((a, i) => (a === "-p" ? [args[i + 1]] : []));
      return { status: 0, stdout: ps.length === 1 ? trees[ps[0]] : "pulse-sys v0.1.0|windows-api\n" };
    },
  };
  const groups = cargoBinGroups(entries, ctx);
  assert.equal(groups.length, 2);
  assert.match(ctx.splits?.get(2)?.reason ?? "", /^feature unification: pulse-sys v0\.1\.0 resolves to \[\] alone and \[windows-api\] in the group/);
});

test("NN09: an entry whose app accepts feature unification stays in its group, with the reason recorded", () => {
  // Pulse lead, 3 Dec: run-pulse calls only pulse_sys::win::known_folder; `windows-api` gates one unreferenced module (pulse-sys lib.rs:14).
  const entries = [0, 1, 2].map((index) => ({ index, kind: "cargo-bin", name: ["pulse", "pulse-gateway", "run-pulse"][index], package: ["pulse-core", "pulse-gateway", "pulse-plugin-launcher"][index], bin: ["pulse", "pulse-gateway", "run-pulse"][index], features: [], ...(index === 2 ? { unifyFeatures: true } : {}) }));
  const trees = { "pulse-core": "pulse-sys v0.1.0|windows-api\n", "pulse-gateway": "pulse-sys v0.1.0|windows-api\n", "pulse-plugin-launcher": "pulse-sys v0.1.0|\n" };
  const ctx = {
    appRoot: path.resolve("/app"), target: { triple: "x86_64-pc-windows-msvc", os: "windows", arch: "x86_64" }, env: {}, warn: () => {}, log: () => {},
    cargoTree: (_root, args) => { const ps = args.flatMap((a, i) => (a === "-p" ? [args[i + 1]] : [])); return { status: 0, stdout: ps.length === 1 ? trees[ps[0]] : "pulse-sys v0.1.0|windows-api\n" }; },
  };
  const groups = cargoBinGroups(entries, ctx);
  assert.equal(groups.length, 1, "one cargo call for all three");
  assert.equal(ctx.splits?.size ?? 0, 0);
  assert.match(ctx.unified?.get(2)?.reason ?? "", /^unifyFeatures: pulse-sys v0\.1\.0 resolves to \[\] alone and \[windows-api\] in the group; the app accepts it/);
  const src = fs.readFileSync(new URL("./stage-sidecar.mjs", import.meta.url), "utf8");
  assert.match(src, /"cargo-bin": \[[^\]]*"unifyFeatures"\]/, "the key is admitted on cargo-bin entries");
  assert.match(src, /unifyFeatures, when given, must be true/);
});
