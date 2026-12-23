import { test } from "node:test";
import assert from "node:assert/strict";
import { isLegalAccepted } from "../dist/Onboarding.js";

const stored = (version, documentsHash) => ({
  legalAccepted: true,
  legalAcceptance: { version, documentsHash, acceptedAt: "2026-10-12T00:00:00.000Z" },
});
const record = (version) => ({ version, documentsHash: "h", acceptedAt: "2026-01-01T00:00:00.000Z", eligibilityBasis: "individual" });

test("the acceptance is stale when the text changed and the version did not", () => {
  assert.equal(isLegalAccepted(stored("2026-09", "sha256:old"), "2026-09", undefined, "sha256:new"), false);
  assert.equal(isLegalAccepted(stored("2026-09", "sha256:new"), "2026-09", undefined, "sha256:new"), true);
});

test("a required version is still checked when a hash is also required, and the hash alone is checked when only it is given", () => {
  assert.equal(isLegalAccepted(stored("2026-08", "sha256:new"), "2026-09", undefined, "sha256:new"), false);
  assert.equal(isLegalAccepted(stored("2026-08", "sha256:new"), undefined, undefined, "sha256:new"), true);
});

test("a bare legacy flag is never an acceptance, with or without a requirement", () => {
  const legacy = { legalAccepted: true };
  assert.equal(isLegalAccepted(legacy), false);
  assert.equal(isLegalAccepted({ ...legacy, legalAcceptance: record("1") }), true);
});

test("with no hash required, the version alone decides", () => {
  assert.equal(isLegalAccepted(stored("2026-09", "sha256:old"), "2026-09"), true);
});

test("a record whose acceptedAt is not canonical UTC is never an acceptance", () => {
  const withAt = (acceptedAt) => ({
    legalAccepted: true,
    legalAcceptance: { version: "2026-09", documentsHash: "sha256:new", acceptedAt, eligibilityBasis: "individual" },
  });
  for (const bad of ["2026-10-12", "2026-10-12T00:00:00Z", "2026-10-12T00:00:00.000+00:00", "not-a-date", ""]) {
    assert.equal(isLegalAccepted(withAt(bad), "2026-09", undefined, "sha256:new"), false, bad);
    assert.equal(isLegalAccepted(withAt(bad)), false, bad);
  }
  assert.equal(isLegalAccepted(withAt("2026-10-12T00:00:00.000Z"), "2026-09", undefined, "sha256:new"), true);
});

test("a reopened agreement is not accepted, even when the host's own check says it is", () => {
  const state = { version: 1, currentStep: 1, completed: [], skipped: false, legalAccepted: true, legalAcceptance: record("v1"), legalReopened: true };
  assert.equal(isLegalAccepted(state, "v1", () => true), false);
  assert.equal(isLegalAccepted({ ...state, legalReopened: undefined }, "v1"), true);
});
