import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import * as scansModule from "./deterministic-scans.mjs";
const { fileScanCache, planScans, runScans, scheduleBrokerHostClassB } = scansModule;

const here = path.dirname(fileURLToPath(import.meta.url));
const scans = Array.from({ length: 6 }, (_, i) => ({ id: `row-${i}`, cwd: "rk" }));
const lanes = { compile: [0, 1, 2, 3], doc: [4], tests: [5] };
async function startedBeforeFirstEnd(pipeline) {
  const started = []; const release = [];
  const done = scheduleBrokerHostClassB({ scans, lanes, carried: () => true, localJobs: 3, pipeline, run: (i) => { started.push(i); return new Promise((resolve) => release.push(resolve)); } });
  await new Promise((resolve) => setImmediate(resolve));
  const count = started.length;
  while (started.length < scans.length || release.length) { release.shift()?.(); await new Promise((resolve) => setImmediate(resolve)); }
  await done;
  return { count, order: started };
}

test("on a broker host every carried row is handed over at once in plan order: the gate sets no limit, and the broker, which holds one job of a repository at a time, orders them", async () => {
  const all = await startedBeforeFirstEnd(Number.POSITIVE_INFINITY);
  assert.equal(all.count, 6); assert.deepEqual(all.order, [0, 1, 2, 3, 4, 5]);
  assert.equal("BROKER_CLASS_B_WINDOW" in scansModule, false);
});
test("every workspace has its own chain, started at the same time", async () => {
  const started = []; const release = [];
  const ws = ["a", "b", "c"].flatMap((w) => [{ id: `${w}1`, cwd: w }, { id: `${w}2`, cwd: w }]);
  const done = scheduleBrokerHostClassB({ scans: ws, lanes: { compile: [0, 1, 2, 3, 4, 5] }, carried: () => true, localJobs: 3, pipeline: 1, run: (i) => { started.push(ws[i].id); return new Promise((r) => release.push(r)); } });
  await new Promise((r) => setImmediate(r));
  assert.deepEqual(started.sort(), ["a1", "b1", "c1"]);
  while (release.length || started.length < 6) { release.shift()?.(); await new Promise((r) => setImmediate(r)); }
  await done;
});
test("the gate hands commands over without a per-workspace limit and without a window of its own, and ci/shards.json solo is no reason to split a compile", () => {
  const gate = fs.readFileSync(path.join(here, "bin", "rightkit-gate.mjs"), "utf8"); const scansSrc = fs.readFileSync(path.join(here, "deterministic-scans.mjs"), "utf8");
  assert.match(gate, /classBPipeline: Number.POSITIVE_INFINITY, \.\.\.\(brokerHost/); assert.doesNotMatch(gate, /classBWindow|BROKER_CLASS_B_WINDOW/); assert.doesNotMatch(scansSrc, /classBWindow|BROKER_CLASS_B_WINDOW/);
  assert.doesNotMatch(scansSrc, /why = "ci\/shards\.json solo"/); assert.doesNotMatch(scansSrc, /clippyBatchPlan\(clippyEntries, \{ solo: shardSolo/);
  assert.doesNotMatch(gate, /solo\.includes\(unit\) \|\| sidecarBoundCrate/);
});

// 2026-12-02 RustRight c6a66a4e: the test batch was submitted only after clippy's receipt, 2.6 s after clippy's job
// ended (JOB_GAP before 8e8c64e3). Tests now queue behind the fast rows at the broker.
test("with the fast-row stop armed, a chain's tests are handed over while its clippy and doc rows still run", async () => {
  const started = []; const release = [];
  const done = scheduleBrokerHostClassB({ scans, lanes, carried: () => true, localJobs: 3, pipeline: Number.POSITIVE_INFINITY, stopBeforeTests: () => false, run: (i) => { started.push(i); return new Promise((resolve) => release.push(resolve)); } });
  await new Promise((resolve) => setImmediate(resolve));
  assert.deepEqual(started, [0, 1, 2, 3, 4, 5], "the test row is queued before any fast row ended");
  while (release.length) { release.shift()(); await new Promise((resolve) => setImmediate(resolve)); }
  await done;
});

test("A1: preSidecarFastDiag drops sidecar-bound crates and test rows while keeping non-Tauri batchable keys identical across Phase 1 and Phase 2", (t) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-a1-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  const write = (rel, body) => {
    const abs = path.join(root, rel);
    fs.mkdirSync(path.dirname(abs), { recursive: true });
    fs.writeFileSync(abs, body);
  };
  write("Cargo.toml", '[workspace]\nmembers = ["crates/core", "crates/app-tauri"]\nresolver = "2"\n');
  write("crates/core/Cargo.toml", '[package]\nname = "core"\nversion = "0.1.0"\nedition = "2021"\n');
  write("crates/core/src/lib.rs", "pub fn ok() -> i32 { 1 }\n");
  write("crates/app-tauri/Cargo.toml", '[package]\nname = "app-tauri"\nversion = "0.1.0"\nedition = "2021"\n');
  write("crates/app-tauri/src/main.rs", "fn main() {}\n");
  write("crates/app-tauri/tauri.conf.json", JSON.stringify({ bundle: { externalBin: ["binaries/engine"] } }));

  const common = {
    changed: ["crates/core/src/lib.rs", "crates/app-tauri/src/main.rs"],
    contentRoot: root,
    liveRoot: root,
    includeTests: true,
    classBBatching: true,
    rustUnits: [
      { name: "core", crate: "core", dir: "crates/core", cargoDir: "." },
      { name: "app-tauri", crate: "app-tauri", dir: "crates/app-tauri", cargoDir: "." },
    ],
  };
  const phase1 = planScans({ ...common, preSidecarFastDiag: true });
  const phase2 = planScans({ ...common, preSidecarFastDiag: false });

  assert.equal(phase1.scans.some((s) => s.id === "clippy:core"), true);
  assert.equal(phase1.scans.some((s) => s.id === "clippy:app-tauri"), false, "sidecar-bound crate deferred out of Phase 1");
  assert.equal(phase1.scans.some((s) => s.class === "B" && /^test:/.test(s.id)), false, "test rows excluded from Phase 1");

  const p1Clippy = phase1.scans.find((s) => s.id === "clippy:core");
  const p2Clippy = phase2.scans.find((s) => s.id === "clippy:core");
  assert.equal(p1Clippy?.batchable?.key, p2Clippy?.batchable?.key, "Phase 1 and Phase 2 share identical non-Tauri group key");
});

test("A3: runScans skips test rows with SKIPPED_FAST_DIAG_FAILED when clippy/doc fails and never caches skipped rows", async (t) => {
  const stoppedOrder = [];
  await scheduleBrokerHostClassB({
    scans,
    lanes,
    carried: () => true,
    localJobs: 2,
    pipeline: 4,
    stopBeforeTests: () => true,
    run: async (i) => { stoppedOrder.push(i); },
  });
  assert.deepEqual(stoppedOrder, [0, 1, 2, 3, 4], "tests index 5 does not run when stopBeforeTests triggers");

  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-a3-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, "package.json"), '{"license":"MIT"}');
  const disk = fileScanCache(path.join(root, "cache"));
  const cachedWrites = [];
  const plan = {
    roots: { contentRoot: root, liveRoot: root, trustedRoot: root },
    scans: [
      { id: "license", class: "A", command: "internal:license", internal: "license", files: ["package.json"] },
      { id: "clippy:core", class: "B", tool: "node", root: "content", args: ["-e", "process.exit(1)"], cwd: "." },
      { id: "test:rust:core", class: "B", tool: "node", root: "content", args: ["-e", "process.exit(0)"], cwd: "." },
    ],
  };
  const forecast = (fps) => fps.map((f) => ({ id: f.id, expected: "run" }));
  const res = await runScans(plan, {
    classes: ["A", "B"],
    classACacheForecast: forecast,
    classBCacheForecast: forecast,
    cache: {
      ...disk,
      digest: (s) => `k-${s.id}`,
      set: (k, v, ...rest) => { cachedWrites.push({ k, v }); return disk.set(k, v, ...rest); },
    },
  });
  const clippyRow = res.scans.find((r) => r.id === "clippy:core");
  const testRow = res.scans.find((r) => r.id === "test:rust:core");
  assert.equal(clippyRow.status, "fail");
  assert.equal(testRow.status, "not-run");
  assert.equal(testRow.code, "SKIPPED_FAST_DIAG_FAILED");
  assert.equal(cachedWrites.some((w) => w.k === "k-test:rust:core"), false, "skipped test row is never written to cache");
});
