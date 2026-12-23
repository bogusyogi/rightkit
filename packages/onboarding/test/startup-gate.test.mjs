import { test } from "node:test";
import assert from "node:assert/strict";
import { isSetupComplete, readStartupGate } from "../dist/startupGate.js";

const state = {
  version: 1, currentStep: 0, completed: ["legal"], skipped: true, legalAccepted: true,
  legalAcceptance: { version: "2", documentsHash: "sha256:x", acceptedAt: "2026-01-01T00:00:00.000Z", eligibilityBasis: "individual" },
};
const requirements = { requiredVersion: "2", requiredDocumentsHash: "sha256:x" };

test("setup is complete only with the current agreement and, when licensing, a settled licence step", () => {
  assert.equal(isSetupComplete(undefined, false, requirements), false);
  assert.equal(isSetupComplete(state, false, requirements), true);
  assert.equal(isSetupComplete(state, false, { ...requirements, requiredVersion: "3" }), false);
  // Skipping the whole setup does not settle the licence step.
  assert.equal(isSetupComplete(state, true, requirements), false);
  assert.equal(isSetupComplete({ ...state, completed: ["legal", "license"] }, true, requirements), true);
});

test("the gate reads the stored progress and turns a failed read into the error phase", async () => {
  const settings = { load: async () => ({ revision: 1, values: { "onboarding.state": state } }) };
  assert.deepEqual(await readStartupGate({ settings, licensingEnabled: async () => false, requirements }), { kind: "app", licensing: false });
  assert.deepEqual(await readStartupGate({ settings, licensingEnabled: async () => true, requirements }), { kind: "setup", licensing: true });
  const error = new Error("no store");
  assert.deepEqual(await readStartupGate({ settings, licensingEnabled: async () => { throw error; }, requirements }), { kind: "error", error });
});
