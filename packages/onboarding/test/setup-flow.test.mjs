import { test } from "node:test";
import assert from "node:assert/strict";
import { modelEntryFromEvent } from "../dist/model-backend.js";
import { nextEntryProgress } from "../dist/model-progress.js";
import { setupControlsReady, setupHardwareReady, setupModelAdvancePatch, setupStepProgressLabel } from "../dist/setup-flow.js";

const STEPS = ["welcome", "models", "hardware", "controls", "commands", "trial", "app-lives", "recognition"];

test("progress counts the visible steps, not the frame's hidden agreement", () => {
  const label = (id) => setupStepProgressLabel(id, STEPS, (position, total) => `Step ${position} of ${total}`);
  assert.equal(label("welcome"), "Step 1 of 8");
  assert.equal(label("models"), "Step 2 of 8");
  assert.equal(label("recognition"), "Step 8 of 8");
  for (const id of STEPS) assert.doesNotMatch(label(id), /of 9/);
});

test("microphone readiness needs the Keychain answer, no pending mic request, no running mic check", () => {
  const base = { permissionBusy: null, keychainState: "ready", micState: "ready", micCheckState: "verified" };
  assert.equal(setupHardwareReady(base), true);
  assert.equal(setupHardwareReady({ ...base, keychainState: "needed" }), false);
  assert.equal(setupHardwareReady({ ...base, keychainState: "waiting" }), false);
  assert.equal(setupHardwareReady({ ...base, permissionBusy: "mic" }), false);
  assert.equal(setupHardwareReady({ ...base, micCheckState: "listening" }), false);
  // A denied or restricted mic does not trap the user; they continue without it.
  assert.equal(setupHardwareReady({ ...base, micState: "denied", micCheckState: "idle" }), true);
  assert.equal(setupHardwareReady({ ...base, micState: "restricted", micCheckState: "idle" }), true);
});

test("shortcuts readiness needs Accessibility on macOS and nothing elsewhere", () => {
  assert.equal(setupControlsReady({ mac: true, accessibilityState: "needed" }), false);
  assert.equal(setupControlsReady({ mac: true, accessibilityState: "waiting" }), false);
  assert.equal(setupControlsReady({ mac: true, accessibilityState: "ready" }), true);
  assert.equal(setupControlsReady({ mac: false, accessibilityState: "needed" }), true);
});

test("the advance patch completes the model step and lands on the next step", () => {
  // Frame builtins: [agreement, welcome, models, hardware, ...]; the model step is builtin index 2.
  const patch = (completed) => setupModelAdvancePatch(completed, { stepIds: STEPS, modelStepId: "models", leadSteps: 1 });
  assert.deepEqual(patch(["legal", "welcome"]), { completed: ["legal", "welcome", "models"], currentStep: 3 });
  assert.deepEqual(patch(["legal", "models"]), { completed: ["legal", "models"], currentStep: 3 });
});

test("the model progress bar never decreases through download, verify and install", () => {
  const entry = (phase, received, total) => modelEntryFromEvent({ id: "model-a", label: "Model A" }, { phase, received, total });
  let last = 0;
  const seen = [];
  const events = [
    ["preparing", 0, 0],
    ["downloading", 100, 1000],
    ["downloading", 600, 1000],
    ["downloading", 500, 1000],
    ["extracting", 0, 0],
    ["verifying", 0, 0],
    ["installed", 0, 0],
  ];
  for (const event of events) {
    last = nextEntryProgress(last, entry(...event));
    seen.push(last);
  }
  for (let i = 1; i < seen.length; i += 1) assert.ok(seen[i] >= seen[i - 1], `progress dropped at event ${i}: ${seen}`);
  assert.equal(seen[4], 1);
  assert.equal(nextEntryProgress(0.7, entry("error", 0, 0)), 0);
});
