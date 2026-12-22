import { test } from "node:test";
import assert from "node:assert/strict";
import { featureChipState, syncChipState } from "../dist/status-chips.js";

const labels = { checking: "c", off: "o", synced: "s", partlySynced: "p", unavailable: "u", waitingOnKeychain: "Waiting k" };
const bridge = { keychainSyncEnabled: true, keychainReady: true };

test("sync chip states", () => {
  assert.deepEqual(syncChipState(null, bridge, labels, "Waiting"), { state: "pending", ok: false });
  assert.equal(syncChipState({ state: "disabled" }, bridge, labels, "Waiting").state, "off");
  assert.equal(syncChipState({ state: "ready" }, { ...bridge, keychainReady: false }, labels, "Waiting").state, "waiting");
  assert.equal(syncChipState({ state: "unavailable" }, bridge, labels, "Waiting").state, "issue");
});

test("feature chip is on only when known, entitled, configured and enabled", () => {
  const all = { settingsLoaded: true, entitled: true, configured: true, enabled: true };
  assert.equal(featureChipState(all), "on");
  assert.equal(featureChipState({ ...all, entitled: null }), "pending");
  assert.equal(featureChipState({ ...all, enabled: false }), "off");
});
