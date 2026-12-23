import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { addJobsFailure } from "../dist/queue/lib/errorMessage.js";
import { countQueueChips, isRunningStage, showsOutputChip } from "../dist/queue/lib/queueView.js";

function job(overrides) {
  return {
    id: "j",
    kind: "youtube",
    stage: "queued",
    pct: 0,
    input: "https://example.com/x",
    title: null,
    needs_auth: null,
    media: null,
    ...overrides,
  };
}

describe("queue chip counts (#224)", () => {
  it("counts running, ready, failed and needs-auth in one pass", () => {
    const counts = countQueueChips([
      job({ id: "a", stage: "queued" }),
      job({ id: "b", stage: "downloading" }),
      job({ id: "c", stage: "done" }),
      job({ id: "d", stage: "error" }),
      job({ id: "e", stage: "cancelled" }),
      job({ id: "f", stage: "queued", needs_auth: "youtube" }),
    ]);
    assert.equal(counts.running, 1);
    assert.equal(counts.ready, 1);
    assert.equal(counts.failed, 1);
    assert.equal(counts.needs, 1);
  });

  it("counts categories and kinds without filtering the list", () => {
    const counts = countQueueChips([
      job({ kind: "youtube" }),
      job({ kind: "youtube" }),
      job({ kind: "local_file" }),
    ]);
    assert.equal(counts.kinds.youtube, 2);
    assert.equal(counts.kinds.local_file, 1);
    assert.equal(counts.categories.media, 2);
    assert.equal(counts.categories.document, 1);
  });

  it("returns zeroed counts for an empty queue", () => {
    const counts = countQueueChips([]);
    assert.equal(counts.running + counts.ready + counts.failed + counts.needs, 0);
    assert.deepEqual(counts.kinds, {});
  });

  it("isRunningStage excludes queued, done, error and cancelled", () => {
    assert.equal(isRunningStage({ stage: "queued" }), false);
    assert.equal(isRunningStage({ stage: "done" }), false);
    assert.equal(isRunningStage({ stage: "error" }), false);
    assert.equal(isRunningStage({ stage: "cancelled" }), false);
    assert.equal(isRunningStage({ stage: "downloading" }), true);
  });
});

describe("output chip (#227)", () => {
  it("hides the default transcribe chip", () => {
    assert.equal(showsOutputChip({ media: null }), false);
    assert.equal(showsOutputChip({ media: { action: "transcribe" } }), false);
  });

  it("shows the chip for non-default outputs", () => {
    assert.equal(showsOutputChip({ media: { action: "both" } }), true);
  });
});

describe("add_jobs failure split (#95)", () => {
  it("returns a whole-batch string with no accepted jobs", () => {
    const failure = addJobsFailure("[down] engine is down");
    assert.deepEqual(failure.accepted, []);
    assert.equal(failure.message, "[down] engine is down");
  });

  it("keeps accepted jobs from a partial success", () => {
    const accepted = [{ id: "a" }];
    const failure = addJobsFailure({ accepted: [accepted], error: "[timeout] rpc timed out" });
    assert.equal(failure.accepted.length, 1);
    assert.equal(failure.message, "[timeout] rpc timed out");
  });
});
