// AA04: scheduleBrokerHostClassB tells `onAllStarted` once the pass's last row has started (after a short grace for its seam
// client to submit) or every row has settled, so work parked behind the pass is sent while the pass's last job still runs.
import test from "node:test";
import assert from "node:assert/strict";
import { scheduleBrokerHostClassB } from "./deterministic-scans.mjs";

const scans = [{ id: "clippy:a", workspace: "w" }, { id: "doc:a", workspace: "w" }, { id: "clippy:b", workspace: "v" }];
const lanes = { compile: [0, 2], doc: [1], tests: [] };

test("AA04: onAllStarted fires while the last broker row is still running, after the grace", async () => {
  const events = [];
  let finishLast;
  const last = new Promise((resolve) => { finishLast = resolve; });
  const done = scheduleBrokerHostClassB({
    scans, lanes, carried: () => true, localJobs: 2, startedGraceMs: 20,
    onAllStarted: () => events.push("told"),
    run: async (i) => { events.push(`start ${i}`); if (i === 1) await last; events.push(`end ${i}`); },
  });
  await new Promise((resolve) => setTimeout(resolve, 80));
  assert.ok(events.includes("told"), `told before the pass ended: ${events.join(", ")}`);
  assert.ok(!events.includes("end 1"), "the last row is still running");
  finishLast();
  await done;
  assert.equal(events.filter((e) => e === "told").length, 1, "told once");
});

test("AA04: onAllStarted fires at once when every row settled, and for a pass with no row", async () => {
  let told = 0;
  const t0 = Date.now();
  await scheduleBrokerHostClassB({ scans, lanes, carried: () => true, localJobs: 2, startedGraceMs: 10_000, onAllStarted: () => { told += 1; }, run: async () => {} });
  assert.equal(told, 1);
  assert.ok(Date.now() - t0 < 5_000, "no grace wait when every row settled");
  let empty = 0;
  await scheduleBrokerHostClassB({ scans: [], lanes: { compile: [], doc: [], tests: [] }, carried: () => true, localJobs: 1, onAllStarted: () => { empty += 1; }, run: async () => {} });
  assert.equal(empty, 1);
});
