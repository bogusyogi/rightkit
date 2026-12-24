import { test } from "node:test";
import assert from "node:assert/strict";
import { HOSTED_PROVIDER_PRESETS } from "@rightkit/agent-ui-core/lib/providerPresets";
import { FIRST_RUN_PROVIDER_IDS, hasProviderCredential } from "@rightkit/agent-ui-hooks/hooks/useDaemonConnection";

const stored = (provider) => [{ provider, configured: true, path: "", source: "env" }];

const hosted = HOSTED_PROVIDER_PRESETS.map((preset) => preset.id);
const onlyFirstRunSatisfies = (ids, has) => {
  assert.deepEqual(Array.from(ids), hosted);
  for (const provider of hosted) assert.equal(has(stored(provider)), true, `${provider} satisfies onboarding`);
  assert.equal(has(stored("tinyfish")), false, "an auxiliary credential does not satisfy first-run setup");
};

test("only a hosted first-run provider's credential satisfies first-run setup", () => {
  onlyFirstRunSatisfies(FIRST_RUN_PROVIDER_IDS, hasProviderCredential);
});

test("a rule that takes any credential, or none, fails that check", () => {
  assert.throws(() => onlyFirstRunSatisfies(FIRST_RUN_PROVIDER_IDS, () => true), assert.AssertionError);
  assert.throws(() => onlyFirstRunSatisfies(FIRST_RUN_PROVIDER_IDS, () => false), assert.AssertionError);
  assert.throws(() => onlyFirstRunSatisfies(new Set(["openrouter"]), hasProviderCredential), assert.AssertionError);
});
