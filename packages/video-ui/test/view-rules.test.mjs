import assert from "node:assert/strict";
import test from "node:test";
import { demoActive } from "../dist/app/demo/view.js";
import { videoFinishingSettings } from "../dist/app/hooks/useVideoSettings.js";
import { durationField, modelKey } from "../dist/app/lib/models.js";
import { FINISHING_DEFAULTS, musicChoiceId, recipeStages } from "../dist/lib/presets.js";
import { dragPreview } from "../dist/editor/gesture.js";
import { readinessCheck } from "../dist/lib/readiness.js";
import { qaVerdict, renderAspect, renderLoudness, shortsPlatform } from "../dist/lib/renderCard.js";
import { retentionAt, retentionChart } from "../dist/lib/retention.js";

// Fixed fault: a square render was labelled 16:9.
test("each render preset reports its own frame shape", () => {
  assert.equal(renderAspect("square"), "1:1");
  assert.equal(renderAspect("reels"), "9:16");
  assert.equal(renderAspect("tiktok"), "9:16");
  assert.equal(renderAspect("youtube"), "16:9");
  assert.equal(renderAspect(undefined), "16:9");
});

test("loudness prefers the normalised figure and QA needs a pass with no issues", () => {
  assert.equal(renderLoudness({ loudness: { after: { input_i: -14 }, measured: { input_i: -20 } } }), -14);
  assert.equal(renderLoudness({ loudness: { measured: { input_i: -20 } } }), -20);
  assert.equal(renderLoudness(undefined), null);
  assert.equal(qaVerdict({ render_hash: "h", status: "pass", issues: 0 }).passed, true);
  assert.equal(qaVerdict({ render_hash: "h", status: "pass", issues: 1 }).passed, false);
});

test("a drop-off takes the nearest retention sample", () => {
  assert.equal(retentionAt([{ out_ms: 0, retention: 100 }, { out_ms: 1000, retention: 70 }], 900), 70);
  assert.equal(retentionAt([], 900), 50);
});

test("an optional check absent from a loaded report is unavailable, not waiting", () => {
  assert.equal(readinessCheck(null, "hdr", true).state, "waiting");
  assert.equal(readinessCheck({ readiness: { checks: [] } }, "hdr", true).state, "unavailable");
  assert.equal(readinessCheck({ readiness: { checks: [] } }, "data_dir").state, "waiting");
  assert.equal(readinessCheck({ readiness: { checks: [{ id: "data_dir", status: "Failed" }] } }, "data_dir").state, "attention");
});

test("a drag preview moves audio but not footage", () => {
  const drag = { kind: "move", clipIds: ["c"], deltaS: 2 };
  const clip = (kind) => ({ id: "c", start: 1, duration: 3, ref: { kind } });
  assert.deepEqual(dragPreview(clip("audio"), drag), { start: 3, duration: 3 });
  assert.deepEqual(dragPreview(clip("video"), drag), { start: 1, duration: 3 });
  assert.deepEqual(dragPreview(clip("video"), { kind: "trim", clip: { id: "c" }, edge: "in", deltaS: 1 }), { start: 2, duration: 2 });
});

test("a session awaiting consent counts as active", () => {
  assert.equal(demoActive({ phase: "awaiting_consent" }), true);
  assert.equal(demoActive({ phase: "sealed" }), false);
});

test("a speech check nobody asked for is not an issue", () => {
  const checks = [{ id: "speech.retranscription", status: "not_applicable" }];
  assert.deepEqual(qaVerdict({ render_hash: "h", status: "pass", issues: 0, checks }).failed, []);
  checks[0].status = "fail";
  assert.equal(qaVerdict({ render_hash: "h", status: "fail", issues: 1, checks }).failed.length, 1);
});

test("a render without captions still passes", () => {
  const checks = [{ id: "captions.sanity", status: "not_applicable" }, { id: "av.sync", status: "pass" }];
  const verdict = qaVerdict({ render_hash: "h", status: "pass", issues: 0, checks });
  assert.equal(verdict.passed, true);
  assert.deepEqual(verdict.failed, []);
});

// Fixed fault: a free duration stopped at 30 s in one screen and 600 s in another.
test("a model without limits offers what the engine accepts", () => {
  assert.deepEqual(durationField({ type: "free", initial: 4 }), { type: "number", min: 1, max: 600, step: 0.5 });
  assert.deepEqual(durationField({ type: "range", min: 2, max: 8, initial: 2 }), { type: "number", min: 2, max: 8, step: 1 });
  assert.equal(modelKey({ provider: "p", model: "m" }), "p/m");
});

test("a recipe run lists its stages, then one render per format", () => {
  const ids = recipeStages(["16:9", "9:16"]).map((row) => row.id);
  assert.deepEqual(ids, ["transcribe", "analyse", "takes", "cut", "captions", "framing", "colour", "audio", "music", "render:16:9", "render:9:16"]);
  assert.equal(musicChoiceId({ assetId: "a", sourceId: "s" }), "s");
  assert.equal(musicChoiceId({ assetId: "a", sourceId: null }), "a");
});

test("a retention plot holds values to 0..100 and marks drops on the curve", () => {
  const frame = { width: 110, height: 100, left: 10, right: 0, top: 0, bottom: 0 };
  const chart = retentionChart([{ out_ms: 0, retention: 140 }, { out_ms: 1000, retention: -5 }], [{ out_start_ms: 1000 }], frame);
  assert.equal(chart.path, "M10.0,0.0 L110.0,100.0");
  assert.deepEqual([chart.markers[0].x, chart.markers[0].y, chart.maxMs], [110, 100, 1000]);
  assert.equal(retentionChart([], [], frame).maxMs, 1);
});

test("a platform id is classed by the name in it", () => {
  assert.equal(shortsPlatform("youtube-shorts"), "shorts");
  assert.equal(shortsPlatform("vertical-short"), "shorts");
  assert.equal(shortsPlatform("instagram-reels"), "reels");
  assert.equal(shortsPlatform("TikTok"), "tiktok");
  assert.equal(shortsPlatform("youtube"), null);
});

test("unset finishing settings read as the recipe's defaults", () => {
  const unset = videoFinishingSettings({}, async () => {});
  assert.deepEqual(
    [unset.colorPreset, unset.audioPreset, unset.lutIntensity, unset.matchShots, unset.burnCaptions, unset.hdrPresetInUse],
    [FINISHING_DEFAULTS.color, FINISHING_DEFAULTS.audio, "100", true, true, false],
  );
  // "None" for audio is a saved choice, not an unset one.
  assert.equal(videoFinishingSettings({ audio_preset: "" }, async () => {}).audioPreset, "");
  assert.equal(videoFinishingSettings({ color_preset: "hdr-soft" }, async () => {}).hdrPresetInUse, true);
});
