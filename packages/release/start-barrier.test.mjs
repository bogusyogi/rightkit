import { test } from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { awaitStartBarrier } from "./start-barrier.mjs";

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
