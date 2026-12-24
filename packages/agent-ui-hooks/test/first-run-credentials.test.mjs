import { test } from "node:test";
import assert from "node:assert/strict";
import { HOSTED_PROVIDER_PRESETS } from "@rightkit/agent-ui-core/lib/providerPresets";
import { FIRST_RUN_PROVIDER_IDS, hasProviderCredential } from "@rightkit/agent-ui-hooks/hooks/useDaemonConnection";

const stored = (provider) => [{ provider, configured: true, path: "", source: "env" }];

test("only a hosted first-run provider's credential satisfies first-run setup", () => {
  const hosted = HOSTED_PROVIDER_PRESETS.map((preset) => preset.id);
  assert.deepEqual(Array.from(FIRST_RUN_PROVIDER_IDS), hosted);
  for (const provider of hosted) assert.equal(hasProviderCredential(stored(provider)), true, `${provider} satisfies onboarding`);
  assert.equal(hasProviderCredential(stored("tinyfish")), false, "an auxiliary credential does not satisfy first-run setup");
});
