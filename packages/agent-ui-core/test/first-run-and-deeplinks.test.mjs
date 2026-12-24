import { test } from "node:test";
import assert from "node:assert/strict";
import {
  ENABLE_PROVIDER_PRESET_SETUP,
  HOSTED_PROVIDER_PRESETS,
  LOCAL_PROVIDER_PRESET,
} from "@rightkit/agent-ui-core/lib/providerPresets";
import { sessionIdFromDeeplink } from "@rightkit/agent-ui-core/lib/sessionLinks";

test("first-run offers the hosted presets and one keyless local route", () => {
  assert.equal(ENABLE_PROVIDER_PRESET_SETUP, true);
  assert.deepEqual(HOSTED_PROVIDER_PRESETS.map((preset) => preset.id), ["openrouter", "minimax"]);
  for (const provider of HOSTED_PROVIDER_PRESETS) {
    assert.equal(provider.kind, "hosted");
    assert.equal(provider.transport, "openai-compatible");
    assert.equal(provider.requiresApiKey, true);
    assert.equal(provider.supportsLocalSmoke, false);
    assert.ok(provider.env, `${provider.id} has env metadata`);
    assert.ok(provider.defaultBaseUrl?.startsWith("http"), `${provider.id} has a base URL`);
    assert.ok(provider.docsUrl.startsWith("http"), `${provider.id} has provider docs`);
  }
  assert.equal(LOCAL_PROVIDER_PRESET.id, "custom-local");
  assert.equal(LOCAL_PROVIDER_PRESET.kind, "local");
  assert.equal(LOCAL_PROVIDER_PRESET.requiresApiKey, false);
  assert.equal(LOCAL_PROVIDER_PRESET.supportsLocalSmoke, true);
});

test("a session deeplink names its session and nothing else does", () => {
  const id = (url) => sessionIdFromDeeplink(url, "example:");
  assert.equal(id("example://session/review%20child%2F1"), "review child/1");
  assert.equal(id("example://session/%20edge%20"), " edge ");
  assert.equal(id("example://recipes/demo"), null);
  assert.equal(id("example://sessions/old-form"), null);
});
