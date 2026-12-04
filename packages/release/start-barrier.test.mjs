import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { awaitStartBarrier } from "./start-barrier.mjs";

// The early package build runs beside the compile stage in the compile stage's snapshot: before its barrier opens it must
// not resolve or create the Cargo target (it falls back into the snapshot until the compile stage proved one) nor check
// split paths against it. A literal guard over both processes; the guarded --to package run is the end-to-end proof.
test("start barrier: build-release and the worker resolve, create and check the split's Cargo target only after go", () => {
  const read = (file) => fs.readFileSync(new URL(file, import.meta.url), "utf8");
  const build = read("./build-release.mjs");
  const worker = read("./release.mjs");
  const late = build.indexOf("const late = splitDeferred ? awaitStartBarrier(");
  assert.ok(late > 0, "build-release waits for the barrier in its build step");
  const calls = (text, needle) => [...text.matchAll(new RegExp(needle.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "g"))].map((m) => m.index);
  for (const at of calls(build, "resolveTargetRoot(cargoToml)")) {
    const line = build.slice(build.lastIndexOf("\n", at), build.indexOf("\n", at));
    assert.ok(at > late || /!targetDeferred \? resolveTargetRoot\(cargoToml\)/.test(line), `resolveTargetRoot before the barrier is guarded: ${line.trim()}`);
  }
  for (const at of calls(build, "resolveSplitArtifacts();")) {
    const line = build.slice(build.lastIndexOf("\n", at), build.indexOf("\n", at));
    assert.ok(at > late || /!splitDeferred\) artifactPaths = resolveSplitArtifacts\(\)/.test(line), `split artifact paths before the barrier are guarded: ${line.trim()}`);
  }
  assert.match(build, /if \(!targetDeferred\) mkdirSync\(cacheTarget, \{ recursive: true \}\);/);
  assert.match(build, /targetDeferred \? \{ run: \(operation\) => operation\(\) \} : createTargetBridge\(/);
  assert.match(worker, /if \(!workerSource \|\| splitPathsAfterBarrier\) return;/);
  const parked = worker.indexOf("await awaitStartBarrier();");
  const checkedAfter = worker.indexOf("if (splitPathsAfterBarrier) {");
  assert.ok(parked > 0 && checkedAfter > parked, "the worker checks the split paths after its barrier");
});

// 2026-12-02 RustRight c6a66a4e on dacd0563: --to compile with no --platform ran the registry admission for the host's
// platform, which loads right-release.config.mjs; RustRight has none, so the compile refused before compiling.
test("the registry admission runs only for a commit that holds a release config, beside the check stage and in the compile stage alike", () => {
  const gate = fs.readFileSync(new URL("./bin/rightkit-gate.mjs", import.meta.url), "utf8");
  assert.match(gate, /const releaseConfigCommitted = \["right-release\.config\.mjs", "right-release\.config\.json"\]\.some/);
  assert.match(gate, /if \(\(compileRuns \|\| checkOnly\) && releaseConfigCommitted && ds && executor\.kind === "broker"/);
  assert.match(gate, /if \(earlyAdmission && checkOnlyRun\) \{/, "a --to check run takes the live-registry verdict too (rightkit#2053)");
  assert.match(gate, /const wantsAdmission = releaseConfigCommitted && shouldRunPackageAdmission\(/);
});

test("start barrier: go hands over the gate's string environment; stop, a gone gate and cancel end the wait", async (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "rk-start-barrier-"));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const file = path.join(dir, "start.json");
  const env = { RIGHT_RELEASE_START_BARRIER: file, RIGHT_RELEASE_START_BARRIER_PID: String(process.pid) };
  setTimeout(() => fs.writeFileSync(file, JSON.stringify({ go: true, env: { RK_GATE_SIDECARS_STAGED: "x", NOT_A_STRING: 2 } })), 50);
  assert.deepEqual(await awaitStartBarrier({ env, pollMs: 5 }), { go: true, env: { RK_GATE_SIDECARS_STAGED: "x" } });
  fs.writeFileSync(file, JSON.stringify({ stop: "the compile stage failed" }));
  assert.match((await awaitStartBarrier({ env, pollMs: 5 })).reason, /the compile stage failed/);
  fs.rmSync(file);
  assert.match((await awaitStartBarrier({ env, pollMs: 5, alive: () => false })).reason, /is gone; nothing was built/);
  let cancelled = false;
  setTimeout(() => { cancelled = true; }, 30);
  assert.equal((await awaitStartBarrier({ env, pollMs: 5, cancelled: () => cancelled })).go, false);
  assert.deepEqual(await awaitStartBarrier({ env: {} }), { go: true, env: {} });
});
