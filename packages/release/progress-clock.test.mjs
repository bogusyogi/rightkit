import assert from "node:assert/strict";
import test from "node:test";
import { progressClock } from "./progress-control.mjs";
import { PARKED_LINE, RELEASED_LINE } from "./start-barrier.mjs";

const MIN = 60_000;
const limits = { inactivityMs: 10 * MIN, absoluteMs: 60 * MIN, tickMs: 30_000 };

const run = (clock, from, to, step = 30_000) => { let reason = null; for (let t = from; t <= to && !reason; t += step) reason = clock.tick(t); return reason; };

test("a step with no progress for the inactivity limit stalls", () => {
  const clock = progressClock({ ...limits, now: 0 });
  assert.equal(run(clock, 30_000, 9.5 * MIN), null);
  assert.match(run(clock, 10 * MIN, 11 * MIN), /no output, file, or CPU progress for 10m/);
});

test("a step parked at the start barrier is not a stall however long the compile stage runs, and is again once released", () => {
  const clock = progressClock({ ...limits, now: 0 });
  clock.output(`${PARKED_LINE}\n`, 1000);
  assert.equal(clock.parked, true);
  assert.equal(run(clock, 30_000, 90 * MIN), null, "parked time counts toward neither limit");
  clock.output(`${RELEASED_LINE}\n`, 90 * MIN);
  assert.equal(clock.parked, false);
  assert.equal(run(clock, 90 * MIN + 30_000, 99.5 * MIN), null);
  assert.match(run(clock, 100 * MIN + 30_000, 102 * MIN), /no output/);
});

test("a suspended host (one monitor tick 24 minutes late) is not a stall", () => {
  const clock = progressClock({ ...limits, now: 0 });
  assert.equal(run(clock, 30_000, 5 * MIN), null);
  assert.equal(clock.tick(29 * MIN), null, "the 24 minutes the host slept are not counted");
  assert.ok(clock.suspendedMs >= 23 * MIN);
  assert.match(run(clock, 29 * MIN + 30_000, 40 * MIN), /no output/);
});

test("the absolute limit counts only running time", () => {
  const clock = progressClock({ ...limits, now: 0 });
  let reason = null;
  for (let t = 30_000; t <= 59 * MIN && !reason; t += 30_000) { clock.progress(t); reason = clock.tick(t); }
  assert.equal(reason, null);
  for (let t = 59 * MIN + 30_000; t <= 62 * MIN && !reason; t += 30_000) { clock.progress(t); reason = clock.tick(t); }
  assert.match(reason, /absolute limit exceeded \(60m\)/);
});
