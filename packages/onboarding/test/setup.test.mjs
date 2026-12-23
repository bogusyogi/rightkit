import { test } from "node:test";
import assert from "node:assert/strict";
import { firstRunGate } from "../dist/first-run-gate.js";
import { finishSetup } from "../dist/setup-finish.js";
import { approximateDownloadMegabytes } from "../dist/model-size.js";
import { PREVIEW_CHORD_NAMES, previewChordKey, setupStatusKind } from "../dist/setup-flow.js";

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
