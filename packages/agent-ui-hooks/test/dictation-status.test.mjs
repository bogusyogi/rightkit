import { test } from "node:test";
import assert from "node:assert/strict";
import { dictationStatus } from "../dist/hooks/useDictation.js";

test("the dictation status line puts recording first, then the queue place, then transcribing", () => {
  assert.equal(dictationStatus("idle", null), null);
  assert.deepEqual(dictationStatus("recording", { position: 2, reason: "loading_model" }), { kind: "recording" });
  assert.deepEqual(dictationStatus("queued", { position: 2, reason: "loading_model" }), { kind: "queuedBehind", ahead: 2, why: "loading" });
  assert.deepEqual(dictationStatus("queued", { position: 0, reason: "dictation_active" }), { kind: "queuedNext", why: "dictating" });
  assert.deepEqual(dictationStatus("queued", null), { kind: "transcribing" });
  assert.deepEqual(dictationStatus("transcribing", null), { kind: "transcribing" });
});
