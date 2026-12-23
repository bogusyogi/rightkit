import { test } from "node:test";
import assert from "node:assert/strict";
import { isActiveStage } from "../dist/queue/lib/jobDisplay.js";
import { isRunningStage } from "../dist/queue/lib/queueView.js";

test("isActiveStage is true only for in-flight stages", () => {
  const active = ["detecting", "downloading", "fetched", "transcribing", "writing"];
  const inactive = ["queued", "done", "error", "cancelled"];
  for (const stage of active) assert.equal(isActiveStage(stage), true, stage);
  for (const stage of inactive) assert.equal(isActiveStage(stage), false, stage);
});

test("isActiveStage with includeQueued also counts queued jobs as in flight", () => {
  assert.equal(isActiveStage("queued", { includeQueued: true }), true);
  assert.equal(isActiveStage("done", { includeQueued: true }), false);
  assert.equal(isActiveStage("error", { includeQueued: true }), false);
  assert.equal(isActiveStage("cancelled", { includeQueued: true }), false);
});

test("isRunningStage agrees with isActiveStage for every stage", () => {
  const stages = ["queued", "detecting", "downloading", "fetched", "transcribing", "writing", "done", "error", "cancelled"];
  for (const stage of stages) {
    assert.equal(isRunningStage({ stage }), isActiveStage(stage), stage);
  }
});
