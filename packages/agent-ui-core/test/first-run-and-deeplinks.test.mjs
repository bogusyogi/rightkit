import { test } from "node:test";
import assert from "node:assert/strict";
import {
  ENABLE_PROVIDER_PRESET_SETUP,
  HOSTED_PROVIDER_PRESETS,
  LOCAL_PROVIDER_PRESET,
} from "@rightkit/agent-ui-core/lib/providerPresets";
import { sessionIdFromDeeplink } from "@rightkit/agent-ui-core/lib/sessionLinks";

const offersFirstRun = (enabled, hosted, local) => {
  assert.equal(enabled, true);
  assert.deepEqual(hosted.map((preset) => preset.id), ["openrouter", "minimax"]);
  for (const provider of hosted) {
    assert.equal(provider.kind, "hosted");
    assert.equal(provider.transport, "openai-compatible");
    assert.equal(provider.requiresApiKey, true);
    assert.equal(provider.supportsLocalSmoke, false);
    assert.ok(provider.env, `${provider.id} has env metadata`);
    assert.ok(provider.defaultBaseUrl?.startsWith("http"), `${provider.id} has a base URL`);
    assert.ok(provider.docsUrl.startsWith("http"), `${provider.id} has provider docs`);
  }
  assert.equal(local.id, "custom-local");
  assert.equal(local.kind, "local");
  assert.equal(local.requiresApiKey, false);
  assert.equal(local.supportsLocalSmoke, true);
};

test("first-run offers the hosted presets and one keyless local route", () => {
  offersFirstRun(ENABLE_PROVIDER_PRESET_SETUP, HOSTED_PROVIDER_PRESETS, LOCAL_PROVIDER_PRESET);
});

test("a preset list that breaks first-run fails that rule", () => {
  const [first, second] = HOSTED_PROVIDER_PRESETS;
  for (const [enabled, hosted, local] of [
    [false, HOSTED_PROVIDER_PRESETS, LOCAL_PROVIDER_PRESET],
    [true, [first], LOCAL_PROVIDER_PRESET],
    [true, [{ ...first, env: "" }, second], LOCAL_PROVIDER_PRESET],
    [true, [{ ...first, requiresApiKey: false }, second], LOCAL_PROVIDER_PRESET],
    [true, HOSTED_PROVIDER_PRESETS, { ...LOCAL_PROVIDER_PRESET, requiresApiKey: true }],
  ]) assert.throws(() => offersFirstRun(enabled, hosted, local), assert.AssertionError);
});

test("a session deeplink names its session and nothing else does", () => {
  const id = (url) => sessionIdFromDeeplink(url, "example:");
  assert.equal(id("example://session/review%20child%2F1"), "review child/1");
  assert.equal(id("example://session/%20edge%20"), " edge ");
  assert.equal(id("example://recipes/demo"), null);
  assert.equal(id("example://sessions/old-form"), null);
});
