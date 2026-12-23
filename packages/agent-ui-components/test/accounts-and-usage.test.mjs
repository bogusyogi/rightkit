import { test } from "node:test";
import assert from "node:assert/strict";
import { hasTurnUsage } from "@rightkit/agent-ui-core/lib/usage/turnUsageProjection";
test("an all-zero turn shows nothing", () => {
  const usage = { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, costUsd: 0, contextTokens: 0, contextPercent: 0 };
  assert.equal(hasTurnUsage(usage), false);
});
