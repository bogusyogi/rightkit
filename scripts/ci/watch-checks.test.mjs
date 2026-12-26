import assert from "node:assert/strict";
import { test } from "node:test";
import { reading } from "./watch-checks.mjs";

const now = Date.parse("2026-12-27T00:30:00Z");
const job = (status, startedAt) => ({ name: "check", status, startedAt });

test("a job at work for 10 minutes is flagged; a queued, finished or shorter one is not", () => {
  const run = (jobs) => reading({ status: "in_progress", conclusion: "", jobs }, now);
  assert.deepEqual(run([job("in_progress", "2026-12-27T00:20:00Z")]).over, [{ name: "check", minutes: 10 }]);
  assert.deepEqual(run([job("in_progress", "2026-12-27T00:20:01Z"), job("queued", "2026-12-27T00:00:00Z"), job("completed", "2026-12-27T00:00:00Z")]).over, []);
});

test("only a run that ended in success passed", () => {
  assert.deepEqual(reading({ status: "completed", conclusion: "success", jobs: [] }, now), { done: true, passed: true, over: [] });
  assert.equal(reading({ status: "completed", conclusion: "cancelled", jobs: [] }, now).passed, false);
});
