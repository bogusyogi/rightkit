import assert from "node:assert/strict";
import { describe, it } from "node:test";
import { addJobsFailure } from "../../src/queue/lib/errorMessage";
import { alreadyQueuedNotice, duplicatesOf } from "../../src/queue/lib/alreadyQueued";

const text = (duplicates: { input: string }[]) => `app: ${duplicates.map((d) => d.input).join(", ")}`;

const dup = (input: string) => ({ input, existing_job_id: `job-${input.length}` });

describe("already queued notice", () => {
  it("reads duplicates from an add_jobs rejection", () => {
    const rejection = { accepted: [], error: "", duplicates: [dup("https://example.com/a")] };
    assert.deepEqual(duplicatesOf(rejection), [dup("https://example.com/a")]);
  });

  it("returns no duplicates for a whole-batch string rejection", () => {
    assert.deepEqual(duplicatesOf("[down] engine is down"), []);
    assert.deepEqual(duplicatesOf(null), []);
  });

  it("is the app's sentence over every duplicate", () => {
    assert.equal(
      alreadyQueuedNotice([dup("https://example.com/a"), dup("https://example.com/b")], text),
      "app: https://example.com/a, https://example.com/b",
    );
  });

  it("is null when nothing was a duplicate", () => {
    assert.equal(alreadyQueuedNotice([], text), null);
  });

  it("duplicate-only rejection has no error message, so it is not a failure", () => {
    const rejection = { accepted: [], error: "", duplicates: [dup("https://example.com/a")] };
    const failed = addJobsFailure(rejection);
    assert.equal(failed.message, "");
    assert.equal(alreadyQueuedNotice(duplicatesOf(rejection), text) !== null, true);
  });

  it("mixed rejection keeps accepted jobs and a real error alongside the notice", () => {
    const rejection = {
      accepted: [{ id: "j1" }],
      error: "[down] engine is down",
      duplicates: [dup("https://example.com/a")],
    };
    const failed = addJobsFailure(rejection);
    assert.equal(failed.accepted.length, 1);
    assert.equal(failed.message, "[down] engine is down");
    assert.notEqual(alreadyQueuedNotice(duplicatesOf(rejection), text), null);
  });
});
