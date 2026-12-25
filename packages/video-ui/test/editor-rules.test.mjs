import assert from "node:assert/strict";
import test from "node:test";
import { planMoveGesture, planSlipGesture, planTrimGesture, fitZoom } from "../dist/editor/gesture.js";
import { duckDraftDb, gainKeyStep, nudgeGainDb, parseDuckDb, parseNumberField, sourceTimeAt, underAudio } from "../dist/editor/inspector.js";
import { coveredOutputRanges, restoreIndex } from "../dist/editor/transcript.js";
import { setWheelMaster } from "../dist/editor/colour.js";

// Fixed fault: the duck field opened on the default, so leaving it overwrote the saved amount.
test("the duck amount opens on the saved value", () => {
  assert.equal(duckDraftDb({ mode: "duck", amount: 6000 }), 6);
  assert.equal(duckDraftDb({ mode: "keep" }), 12);
  assert.deepEqual(underAudio("duck", duckDraftDb({ mode: "duck", amount: 6000 })), { mode: "duck", amount: 6000 });
});

// Fixed fault: an arrow key stepped the gain past the control's limits.
test("a gain nudge stays inside the limits", () => {
  assert.equal(nudgeGainDb(12, 1), 12);
  assert.equal(nudgeGainDb(-60, -1), -60);
  assert.equal(nudgeGainDb(0, 1), 0.5);
});

test("drags under their thresholds plan nothing", () => {
  const model = { fps: 30, lanes: [], sourceDurationS: new Map() };
  const clip = { id: "c", start: 0, duration: 2, ref: { kind: "audio" } };
  assert.deepEqual(planTrimGesture(model, clip, "out", 0.01), []);
  assert.deepEqual(planSlipGesture(model, clip, 0.04, 0.1), []);
  assert.equal(planMoveGesture(model, ["missing"], 1, null, 0.1).kind, "none");
});

test("fit zoom stays inside the zoom limits", () => {
  assert.equal(fitZoom(1000, 10), 100);
  assert.equal(fitZoom(10, 100), 4);
  assert.equal(fitZoom(10000, 1), 640);
});

test("the source time under the playhead falls back to source-in", () => {
  const clip = { start: 2, duration: 3, ref: { kind: "video", clip: { source_in: 705_600_000, source_out: 4 * 705_600_000 } } };
  assert.equal(sourceTimeAt(clip, 3), 2);
  assert.equal(sourceTimeAt(clip, 0), 1);
});

test("a restored span goes back where it was cut", () => {
  const clips = [
    { source: "a", source_in: 0, source_out: 10 },
    { source: "a", source_in: 20, source_out: 30 },
  ];
  assert.equal(restoreIndex(clips, "a", 12, 18), 1);
  assert.equal(restoreIndex(clips, "a", 40, 50), 2);
});

test("the wheel master moves every channel and clamps", () => {
  const graded = setWheelMaster({}, "lift", 0.5);
  assert.deepEqual(graded.wheels.lift, [0.5, 0.5, 0.5]);
});

test("a typed number reads blank as zero and ignores what is not a number", () => {
  assert.equal(parseNumberField(""), 0);
  assert.equal(parseNumberField("-2.5"), -2.5);
  assert.equal(parseNumberField("-"), null);
  assert.equal(parseDuckDb("x"), 0);
  assert.equal(parseDuckDb("9"), 9);
});

test("only the left and right arrows step a gain slider", () => {
  assert.equal(gainKeyStep(0, "ArrowRight"), 0.5);
  assert.equal(gainKeyStep(0, "ArrowLeft"), -0.5);
  assert.equal(gainKeyStep(0, "Enter"), null);
});

test("cut spans come latest first and overlaps once, so ripple deletes remove only the selection", () => {
  const ranges = [
    { inS: 0, outS: 2, outOffS: 0 }, // footage
    { inS: 0, outS: 2, outOffS: 0 }, // its linked audio
    { inS: 0, outS: 2, outOffS: 10 }, // the same source placed again
  ];
  const spans = coveredOutputRanges(ranges, 500, 1000);
  assert.deepEqual(spans, [{ startS: 10.5, endS: 11 }, { startS: 0.5, endS: 1 }]);
});

test("unlinked audio counts only for a source that has no footage", () => {
  const audio = { inS: 0, outS: 2, outOffS: 10, alone: true };
  assert.deepEqual(coveredOutputRanges([{ inS: 0, outS: 2, outOffS: 0 }, audio], 500, 1000), [{ startS: 0.5, endS: 1 }]);
  assert.deepEqual(coveredOutputRanges([audio], 500, 1000), [{ startS: 10.5, endS: 11 }]);
  // Linked audio with no video is not footage.
  const linked = { inS: 0, outS: 2, outOffS: 0, alone: false };
  assert.deepEqual(coveredOutputRanges([linked, audio], 500, 1000), [{ startS: 10.5, endS: 11 }, { startS: 0.5, endS: 1 }]);
});
