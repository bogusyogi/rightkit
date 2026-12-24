import { test } from "node:test";
import assert from "node:assert/strict";
import { firstRunGate, firstRunReadingFromSettings } from "../dist/first-run-gate.js";
import { outstandingSetupCount } from "../dist/feature-setup.js";
import { finishSetup } from "../dist/setup-finish.js";
import { approximateDownloadMegabytes } from "../dist/model-size.js";
import { PREVIEW_CHORD_NAMES, micCheckView, previewChordKey, setupDeviceStepReady, setupStatusKind, showsMicSetupStatus } from "../dist/setup-flow.js";

test("gate: loading, setup before legal, then ready", () => {
  assert.equal(firstRunGate(undefined, true), "loading");
  assert.equal(firstRunGate(true, undefined), "loading");
  assert.equal(firstRunGate(false, false), "onboarding");
  assert.equal(firstRunGate(true, false), "legal");
  assert.equal(firstRunGate(true, true), "ready");
});

function finishPort(overrides = {}) {
  const calls = [];
  const step = (name) => async () => { calls.push(name); };
  return {
    calls,
    port: {
      saveCompletion: step("save"),
      asides: [step("aside1"), step("aside2")],
      registerHotkeys: step("hotkeys"),
      park: step("park"),
      ...overrides,
    },
  };
}

test("finish runs in order and parks", async () => {
  const { calls, port } = finishPort();
  await finishSetup(port);
  assert.deepEqual(calls, ["save", "aside1", "aside2", "hotkeys", "park"]);
});

test("finish does not park without hotkeys, and ignores aside and park failures", async () => {
  const refused = async () => { throw new Error("no"); };
  const unregistered = finishPort({ registerHotkeys: refused });
  await finishSetup(unregistered.port);
  assert.ok(!unregistered.calls.includes("park"));
  await finishSetup(finishPort({ asides: [refused], park: refused }).port);
});

test("a failed save stops the finish", async () => {
  const { calls, port } = finishPort({ saveCompletion: async () => { throw new Error("disk"); } });
  await assert.rejects(finishSetup(port), /disk/);
  assert.deepEqual(calls, []);
});

test("download size rounds to ten decimal megabytes", () => {
  assert.equal(approximateDownloadMegabytes(484_000_000), 480);
  assert.equal(approximateDownloadMegabytes(486_000_000), 490);
});

test("preview chord names and status kinds", () => {
  const format = (chord) => [chord.toUpperCase()];
  assert.equal(previewChordKey("Control", PREVIEW_CHORD_NAMES, format), "CTRL");
  assert.equal(previewChordKey("Meta", PREVIEW_CHORD_NAMES, format), "WIN");
  assert.equal(previewChordKey("a", PREVIEW_CHORD_NAMES, format), null);
  const sentences = { micReady: "ready", audioDetected: "heard" };
  assert.deepEqual(["", "ready", "heard", "else"].map((s) => setupStatusKind(s, sentences)), ["none", "micReady", "audioDetected", "other"]);
});

test("microphone line priority, retry and badge", () => {
  const view = (micState, micSignalSeen, micCheckState) => micCheckView({ micState, micSignalSeen, micCheckState });
  assert.equal(view("restricted", true, "no_signal").line, "restricted");
  assert.equal(view("denied", true, "idle").line, "denied");
  assert.equal(view("needed", false, "idle").line, "needsAccess");
  assert.deepEqual(view("ready", true, "no_signal"), { line: "heard", canRetry: true, badge: "ready" });
  assert.deepEqual(view("ready", false, "unavailable"), { line: "unavailable", canRetry: true, badge: "ready" });
  assert.equal(view("ready", false, "no_signal").line, "noSignal");
  assert.deepEqual(view("waiting", false, "listening"), { line: "needsAccess", canRetry: false, badge: "waiting" });
  assert.equal(view("ready", false, "listening").line, "prompt");
});

test("status line and device step readiness", () => {
  assert.equal(showsMicSetupStatus("audioDetected", true), false);
  assert.equal(showsMicSetupStatus("audioDetected", false), true);
  assert.equal(showsMicSetupStatus("micReady", false), false);
  const input = { permissionBusy: null, keychainState: "ready", micState: "ready", micCheckState: "listening", mac: true, accessibilityState: "ready" };
  assert.equal(setupDeviceStepReady("hardware", input), false);
  assert.equal(setupDeviceStepReady("controls", input), true);
});

test("first-run reading from settings", () => {
  const legal = { contract: { version: "1", documentsHash: "h" }, isCanonicalTimestamp: () => true };
  assert.deepEqual(firstRunReadingFromSettings({}, legal), { onboarded: false, legalAccepted: false, priorAcceptance: false });
  const accepted = { onboarding_complete: true, legal_acceptance_version: "1", legal_accepted_at: "t", legal_eligibility_basis: "individual", legal_material_sha256: "h" };
  assert.deepEqual(firstRunReadingFromSettings(accepted, legal), { onboarded: true, legalAccepted: true, priorAcceptance: true });
  assert.equal(firstRunReadingFromSettings({ ...accepted, legal_material_sha256: "old" }, legal).legalAccepted, false);
});

test("a review counts missing permissions, optional items and startup when off", () => {
  assert.equal(outstandingSetupCount(2, 1, true), 4);
  assert.equal(outstandingSetupCount(0, 1, false), 1);
});
