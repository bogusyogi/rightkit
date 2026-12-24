import assert from "node:assert/strict";
import test from "node:test";
import { demoActive } from "../dist/app/demo/view.js";
import { dragPreview } from "../dist/editor/gesture.js";
import { readinessCheck } from "../dist/lib/readiness.js";
import { qaVerdict, renderAspect, renderLoudness } from "../dist/lib/renderCard.js";
import { retentionAt } from "../dist/lib/retention.js";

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
