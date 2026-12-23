import { test } from "node:test";
import assert from "node:assert/strict";
import {
  featureReelControlState,
  featureReelReducedMotionChanged,
  initialFeatureAutoAdvance,
  shouldFeatureReelAutoAdvance,
  toggleFeatureReelAutoAdvance,
} from "../dist/feature-reel.js";

const LABELS = { pause: "Pause carousel", resume: "Resume carousel" };

test("feature reel keeps explicit playback separate from transient pauses", () => {
  assert.equal(initialFeatureAutoAdvance(true), false);
  assert.equal(initialFeatureAutoAdvance(false), true);
  assert.equal(shouldFeatureReelAutoAdvance(true, false, false), true);
  assert.equal(shouldFeatureReelAutoAdvance(true, true, false), false);
  assert.equal(shouldFeatureReelAutoAdvance(true, false, true), false);

  assert.deepEqual(featureReelControlState(true, LABELS), { label: "Pause carousel", paused: false });
  assert.deepEqual(featureReelControlState(false, LABELS), { label: "Resume carousel", paused: true });
});

test("feature reel Resume clears transient pauses and reduced-motion changes only pause", () => {
  const resumed = toggleFeatureReelAutoAdvance({ autoAdvanceEnabled: false, pausedByHover: true, pausedByFocus: true });
  assert.deepEqual(resumed, { autoAdvanceEnabled: true, pausedByHover: false, pausedByFocus: false });

  const reduced = featureReelReducedMotionChanged(resumed, true);
  assert.equal(reduced.autoAdvanceEnabled, false);
  const preferenceDisabled = featureReelReducedMotionChanged(reduced, false);
  assert.equal(preferenceDisabled.autoAdvanceEnabled, false);
});
