// NN09: a sidecar build split for feature unification keeps its reason (Pulse Tier 1 t8: run-pulse was sent
// alone because pulse-sys resolves without windows-api alone and with it beside pulse-core and pulse-gateway; the reason was only
// on the warm-up's stderr, so the run's measurement saw a split with no reason).
import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { cargoBinGroups } from "./stage-sidecar.mjs";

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
