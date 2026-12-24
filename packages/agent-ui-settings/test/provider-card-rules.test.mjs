import { test } from "node:test";
import assert from "node:assert/strict";
import { providerCardFacts } from "@rightkit/agent-ui-settings/hooks/useProvidersTab";

const snapshot = (over = {}) => ({
  binaryInstalled: true,
  auth: { state: "signed_out", launchReady: false, detectedSignedIn: true },
  attestation: null,
  ...over,
});

test("a provider card names the sign-in, the harness check and whether it can act", () => {
  const facts = providerCardFacts(snapshot(), { pending: false, defaultIsolationMode: "gateway" });
  assert.equal(facts.signIn, "signedInElsewhere");
  assert.deepEqual(facts.harness, { kind: "awaiting" });
  assert.equal(facts.isolationMode, "gateway");
  assert.equal(facts.disabled, false);
  assert.equal(facts.action, "login");
  assert.equal(providerCardFacts(snapshot({ binaryInstalled: false }), { pending: false, defaultIsolationMode: "x" }).disabled, true);
});

test("a failed attestation counts its failed probes", () => {
  const attestation = { qualified: false, ageLabel: null, attestation: { failedProbes: ["a", "b"], isolationMode: "native" } };
  const facts = providerCardFacts(snapshot({ attestation }), { pending: false, defaultIsolationMode: "gateway" });
  assert.deepEqual(facts.harness, { kind: "failed", failedProbes: 2 });
  assert.equal(facts.isolationMode, "native");
});
