import assert from "node:assert/strict";
import { test } from "node:test";
import type { TranscriptDetail } from "../../src/queue/contract.ts";
import { transcriptViewState } from "../../src/queue/controllers/useTranscriptDetailController.ts";

const actions = (over: Partial<TranscriptDetail>) => {
  const { canCopy, canSaveAs, canOpenSource, fileTarget, canRerun } = transcriptViewState({
    id: "1", url: "https://example.com/a", kind: "youtube", text: "words", slides: [], ...over,
  });
  return { canCopy, canSaveAs, canOpenSource, fileTarget, canRerun };
};

test("a transcript offers every action, and its file is the one that opens", () => {
  assert.deepEqual(actions({ media_path: "/a.mp4" }), {
    canCopy: true, canSaveAs: true, canOpenSource: true, fileTarget: "transcript", canRerun: true,
  });
});

test("a saved download without text opens as media and cannot be saved as text or run again", () => {
  assert.deepEqual(actions({ text: " ", media_path: "/a.mp4" }), {
    canCopy: true, canSaveAs: false, canOpenSource: true, fileTarget: "media", canRerun: false,
  });
});

test("a carousel has no single text to copy or save", () => {
  const carousel = actions({ kind: "carousel", slides: ["/1.jpg"] });
  assert.equal(carousel.canCopy, false);
  assert.equal(carousel.canSaveAs, false);
});

test("a local file has no address to open; an empty record has no file", () => {
  assert.equal(actions({ url: "/Users/a/b.mp3" }).canOpenSource, false);
  assert.equal(actions({ url: "/Users/a/b.mp3" }).canRerun, true);
  assert.equal(actions({ text: "" }).fileTarget, null);
});
