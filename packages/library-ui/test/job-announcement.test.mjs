import { describe, it } from "node:test";
import assert from "node:assert/strict";
import { announceJobChanges } from "../dist/queue/lib/jobAnnouncement.js";

const job = (over) => ({
  id: "j1",
  input: "https://example.com/a",
  kind: "article",
  stage: "queued",
  pct: 0,
  title: null,
  error: null,
  ...over,
});

const labels = {
  jobFinished: (name) => `done:${name}`,
  jobFailed: (name, error) => `failed:${name}:${error}`,
};

describe("job completion announcements (#100)", () => {
  it("announces a job that newly finishes, once", () => {
    const first = announceJobChanges(new Map(), [job({ stage: "done", title: "Episode 4" })], labels);
    assert.equal(first.message, "done:Episode 4");
    const again = announceJobChanges(first.next, [job({ stage: "done", title: "Episode 4" })], labels);
    assert.equal(again.message, "");
  });

  it("announces a failure with its error and falls back to the input", () => {
    const { message } = announceJobChanges(new Map([["j1", "downloading"]]), [
      job({ stage: "error", error: "Sign-in required" }),
    ], labels);
    assert.equal(message, "failed:https://example.com/a:Sign-in required");
  });

  it("stays quiet for progress and cancels", () => {
    const seen = new Map([["j1", "queued"]]);
    assert.equal(announceJobChanges(seen, [job({ stage: "transcribing" })], labels).message, "");
    assert.equal(announceJobChanges(seen, [job({ stage: "cancelled" })], labels).message, "");
  });
});
