import { test } from "node:test";
import assert from "node:assert/strict";
import { dictationCueFor } from "../dist/tone.js";
import { dictationErrorRules } from "../dist/dictation-errors.js";
import { createErrorHumanizer } from "../dist/humanize-error.js";
import { focusLeftRegion } from "../dist/feature-reel.js";

test("dictation states map to cues", () => {
  assert.equal(dictationCueFor("recording"), "recording_start");
  assert.equal(dictationCueFor("transcribing"), "recording_stop");
  assert.equal(dictationCueFor("pasted"), "pasted");
  assert.equal(dictationCueFor("paste_sent_unconfirmed"), "pasted");
  assert.equal(dictationCueFor("error"), "error");
  assert.equal(dictationCueFor("idle"), null);
});

test("engine errors are classified in order", () => {
  const humanize = createErrorHumanizer(
    dictationErrorRules({ wakeWordUnavailable: "w", noRecentTranscript: "n", internalState: "i", clipboard: "c" }),
    { fallback: "f" },
  );
  assert.equal(humanize("Error: E_PERMISSION: Allow access."), "Allow access.");
  assert.equal(humanize("Wake word is not available"), "w");
  assert.equal(humanize("no recent fill"), "n");
  assert.equal(humanize("settings lock poisoned"), "i");
  assert.equal(humanize("clipboard permission"), "c");
  assert.equal(humanize("Microphone denied"), "Microphone denied");
  assert.equal(humanize("boom"), "f");
});

test("focus leaves the region only when it moves outside", () => {
  const inside = {};
  const region = { contains: (node) => node === inside };
  assert.equal(focusLeftRegion(region, inside), false);
  assert.equal(focusLeftRegion(region, null), true);
});
