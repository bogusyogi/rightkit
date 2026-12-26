import assert from "node:assert/strict";
import { test } from "node:test";
import { copyFormatFor, timestampsAtStart } from "../../src/queue/controllers/useTranscriptDetailController";

test("a record opens with its timed lines unless the reader turned them off or it has none", () => {
  const timed = { timed_text: "[0:01] hello" };
  assert.equal(timestampsAtStart(timed), true);
  assert.equal(timestampsAtStart(timed, true), true);
  assert.equal(timestampsAtStart(timed, false), false);
  assert.equal(timestampsAtStart({ timed_text: "  " }, true), false);
  assert.equal(timestampsAtStart({ timed_text: null }, true), false);
});

test("copy keeps the timestamps only when they are visible, exist and are wanted", () => {
  const all = { visible: true, hasTimedText: true, keepTimestamps: true };
  assert.equal(copyFormatFor(all), "txtTime");
  assert.equal(copyFormatFor({ ...all, visible: false }), "txt");
  assert.equal(copyFormatFor({ ...all, hasTimedText: false }), "txt");
  assert.equal(copyFormatFor({ ...all, keepTimestamps: false }), "txt");
});
