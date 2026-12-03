// GC-A35 (runScans `dispatchGate`): the compile stage starts the app compile pass while its local steps (sidecar builds,
// web-build, windows-identity, staging) still run. The pass plans and looks up its rows, sends nothing until the gate opens,
// and sends nothing at all when the gate says those steps failed.
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { test } from "node:test";
import { fileScanCache, runScans } from "./deterministic-scans.mjs";

function fixture(t) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "rk-dispatch-gate-"));
  t.after(() => fs.rmSync(root, { recursive: true, force: true }));
  fs.writeFileSync(path.join(root, "package.json"), '{"license":"MIT"}');
  const marker = path.join(root, "dispatches.jsonl");
  const program = `require('node:fs').appendFileSync(${JSON.stringify(marker)}, 'ran\\n')`;
  const scans = ["alpha", "beta"].map((name) => {
    const args = ["--eval", program, "--", "-p", "one", "--message-format=short"];
    return { id: `check:${name}`, class: "B", root: "content", cwd: ".", tool: "node", args, command: `${process.execPath} ${args.join(" ")}` };
  });
  const disk = fileScanCache(path.join(root, "cache"));
  const cache = { ...disk, digest: (scan) => `input-of-${scan.id}` };
  const plan = { roots: { contentRoot: root, liveRoot: root }, scans };
  const dispatches = () => (fs.existsSync(marker) ? fs.readFileSync(marker, "utf8").split("\n").filter(Boolean).length : 0);
  return { plan, cache, dispatches };
}

function gate() {
  let open; const promise = new Promise((resolve) => { open = resolve; });
  return { promise, open };
}

const tick = (ms = 150) => new Promise((resolve) => setTimeout(resolve, ms));

test("the pass looks up its rows while the gate is shut and sends them only when it opens", async (t) => {
  const f = fixture(t);
  const g = gate();
  let decided; const decision = new Promise((resolve) => { decided = resolve; });
  let forecasts = 0;
  const forecast = (rows, { phase } = {}) => { forecasts += 1; if (phase === "invocations") decided(); return rows.map(({ id }) => ({ id, expected: "run" })); };
  const running = runScans(f.plan, { classes: ["B"], classAEarlier: true, cache: f.cache, classBCacheForecast: forecast, dispatchGate: g.promise });
  await Promise.race([decision, tick(10000)]);
  assert.ok(forecasts >= 2, "the cache decision (members, then invocations) is made while the gate is shut");
  await tick();
  assert.equal(f.dispatches(), 0, "nothing is sent while the gate is shut");
  g.open(true);
  const result = await running;
  assert.equal(result.ok, true);
  assert.equal(f.dispatches(), 2);
});

test("a gate that says the steps before the compile failed sends nothing and names why", async (t) => {
  const f = fixture(t);
  const g = gate();
  const running = runScans(f.plan, { classes: ["B"], classAEarlier: true, cache: f.cache, classBCacheForecast: (rows) => rows.map(({ id }) => ({ id, expected: "run" })), dispatchGate: g.promise });
  await tick();
  g.open(false);
  const result = await running;
  assert.equal(f.dispatches(), 0);
  assert.equal(result.ok, false);
  for (const row of result.scans.filter((r) => r.class === "B")) {
    assert.equal(row.status, "not-run");
    assert.equal(row.code, "STEPS_BEFORE_COMPILE_FAILED");
  }
});

test("without a cache decision the gate still holds every send", async (t) => {
  const f = fixture(t);
  const g = gate();
  const running = runScans(f.plan, { classes: ["B"], classAEarlier: true, cache: f.cache, dispatchGate: g.promise });
  await tick();
  assert.equal(f.dispatches(), 0);
  g.open(true);
  const result = await running;
  assert.equal(result.ok, true);
  assert.equal(f.dispatches(), 2);
});

test("no gate: the pass sends at once, as before", async (t) => {
  const f = fixture(t);
  const result = await runScans(f.plan, { classes: ["B"], classAEarlier: true, cache: f.cache });
  assert.equal(result.ok, true);
  assert.equal(f.dispatches(), 2);
});
