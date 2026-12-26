import assert from "node:assert/strict";
import test from "node:test";
import { demoActive } from "../dist/app/demo/view.js";
import { videoFinishingSettings } from "../dist/app/hooks/useVideoSettings.js";
import { durationField, MAX_DURATION_S, modelKey, PROMPT_MAX_DURATION_S, unlistedChoices } from "../dist/app/lib/models.js";
import { FINISHING_DEFAULTS, musicChoiceId, recipeStages } from "../dist/lib/presets.js";
import { clipEditOptions, dragPreview, dropSlotTimeS, menuSelection } from "../dist/editor/gesture.js";
import { clipWaveformBars, hasSourceDuration } from "../dist/editor/useClipMedia.js";
import { underAudioEdit } from "../dist/editor/inspector.js";
import { engineHealth } from "../dist/hooks/useEngine.js";
import { hdrPresetUnavailable } from "../dist/hooks/useHdrToSdr.js";
import { batchProblem, batchRunState } from "../dist/app/hooks/useVideoBatchDelivery.js";
import { importComplete } from "../dist/app/hooks/useVideoProjects.js";
import { progressViewModel } from "../dist/app/lib/progressViewModel.js";
import { hostDetail } from "../dist/app/lib/genright.js";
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

// A prompt shot's estimate does not grow with its length, so its free field stays short.
test("a model without limits is capped by the caller's screen", () => {
  const free = { type: "free", initial: 4 };
  assert.deepEqual(durationField(free, PROMPT_MAX_DURATION_S), { type: "number", min: 1, max: 30, step: 0.5 });
  assert.deepEqual(durationField(free, MAX_DURATION_S), { type: "number", min: 1, max: 600, step: 0.5 });
  assert.deepEqual(durationField({ type: "range", min: 2, max: 8, initial: 2 }, PROMPT_MAX_DURATION_S), { type: "number", min: 2, max: 8, step: 1 });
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

test("the run control says why it is held back", () => {
  const state = { loaded: true, drifted: false, qualified: 2, fullyDelivered: true };
  assert.deepEqual(batchRunState(state), { action: "delivered", blocked: "delivered" });
  assert.deepEqual(batchRunState({ ...state, drifted: true }), { action: "run", blocked: "drift" });
  assert.deepEqual(batchRunState({ ...state, readError: "r" }), { action: "delivered", blocked: null });
  assert.deepEqual(batchRunState({ ...state, fullyDelivered: false }), { action: "resume", blocked: null });
  assert.deepEqual(batchRunState({ ...state, loaded: false, fullyDelivered: false }), { action: "run", blocked: null });
});

test("a batch shows one failure, in order", () => {
  const all = { coverError: "row", error: "action", readError: "read", cancelled: true, runError: "run" };
  assert.deepEqual(batchProblem(all), { kind: "cover", key: "row" });
  assert.deepEqual(batchProblem({ ...all, coverError: undefined }), { kind: "error", message: "action" });
  assert.deepEqual(batchProblem({ readError: "read", cancelled: true }), { kind: "error", message: "read" });
  assert.deepEqual(batchProblem({ cancelled: true, runError: "run" }), { kind: "cancelled" });
  assert.deepEqual(batchProblem({ cancelled: false, runError: "run" }), { kind: "error", message: "run" });
  assert.equal(batchProblem({ cancelled: false }), null);
});

// Fixed fault: an unknown source duration drew the wrong stretch of the file.
test("a waveform without its source duration has no bars", () => {
  assert.deepEqual(clipWaveformBars([0.1, 0.9], undefined, 0, 1, 2), []);
  assert.deepEqual(clipWaveformBars([0.1, 0.9], 0, 0, 1, 2), []);
  assert.deepEqual(clipWaveformBars(null, 2, 0, 1, 2), []);
  assert.deepEqual(clipWaveformBars([0.1, 0.9], 2, 1, 2, 1), [0.9]);
});

test("a ready engine is ok; otherwise the first error wins", () => {
  assert.deepEqual(engineHealth({ state: "ready", last_error: "old" }, null, null), { error: "old", tone: "ok", state: "ready" });
  assert.deepEqual(engineHealth({ state: "failed", last_error: "engine" }, "status", "doctor"), { error: "status", tone: "bad", state: "attention" });
  assert.deepEqual(engineHealth({ state: "failed", last_error: "engine" }, null, "doctor"), { error: "engine", tone: "bad", state: "attention" });
  assert.deepEqual(engineHealth(null, null, null), { error: null, tone: "warn", state: "starting" });
});

test("an import succeeds only with nothing missing or unverified", () => {
  assert.equal(importComplete({ missing: [], unverified: [] }), true);
  assert.equal(importComplete({ missing: ["a"], unverified: [] }), false);
  assert.equal(importComplete({ missing: [], unverified: ["a"] }), false);
});

test("a clip menu offers the edits the clip and the engine allow", () => {
  const video = { id: "v", ref: { kind: "video" } };
  const model = { lanes: [{ kind: "video", clips: [video] }] };
  const audio = { id: "a", ref: { kind: "audio" } };
  assert.deepEqual(clipEditOptions(model, video, { extensions: ["edit.split"] }), { cuttable: true, canSplit: true, canSlip: false, linkTarget: null });
  assert.equal(clipEditOptions(model, audio, null).linkTarget, video);
  assert.equal(clipEditOptions(model, { id: "t", ref: { kind: "title" } }, { extensions: ["edit.split"] }).canSplit, false);
});

test("a right-click selects only its clip, and a drop slot sits after the clip before it", () => {
  assert.deepEqual(menuSelection(true, "c"), new Set(["c"]));
  assert.equal(menuSelection(false, "c"), null);
  assert.equal(dropSlotTimeS([{ start: 1, duration: 2 }], 1), 3);
  assert.equal(dropSlotTimeS([{ start: 1, duration: 2 }], 0), 0);
});

test("HDR presets are unavailable only when the computer is known not to convert", () => {
  assert.equal(hdrPresetUnavailable("hdr-soft", false), true);
  assert.equal(hdrPresetUnavailable("hdr-soft", undefined), false);
  assert.equal(hdrPresetUnavailable("neutral", false), false);
});

test("the render's output time is its progress, not time spent", () => {
  const progress = { jobs: {}, stages: [], error: null, render: { out_time_ms: 1500, total_ms: 3000 } };
  assert.equal(progressViewModel(progress, "failed", null, true, false).renderOutTimeMs, 1500);
  assert.equal(progressViewModel({ ...progress, render: null }, "failed", null, true, false).renderOutTimeMs, undefined);
});

test("an unlisted pick is kept and a malformed host status is worded by the host", () => {
  const choices = { providers: ["p"], models: [{ model: "m" }] };
  assert.deepEqual(unlistedChoices(choices, "p", "m"), { provider: null, model: null });
  assert.deepEqual(unlistedChoices(choices, "q", "n"), { provider: "q", model: "n" });
  assert.equal(hostDetail({ state: "unavailable", malformedStatus: true }, "not ready"), "not ready");
  assert.equal(hostDetail({ state: "unavailable", detail: "d" }, "not ready"), "d");
});

test("the under-audio edit carries the chosen mode, and the waveform box needs a source duration", () => {
  assert.deepEqual(underAudioEdit("a1", "duck", -12), { type: "set_under", audio_id: "a1", under: { mode: "duck", amount: -12000 } });
  assert.deepEqual(underAudioEdit("a1", "mute", -12).under, { mode: "mute" });
  assert.deepEqual([undefined, 0, 2].map(hasSourceDuration), [false, false, true]);
});
