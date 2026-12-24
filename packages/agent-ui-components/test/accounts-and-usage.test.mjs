import { test } from "node:test";
import assert from "node:assert/strict";
import { hasTurnUsage } from "@rightkit/agent-ui-core/lib/usage/turnUsageProjection";
import { contextUsage } from "@rightkit/agent-ui-components/components/app/usageDerivations";

const noContext = { contextPercent: 0, contextTokens: 0, promptTokens: 0, completionTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, costUsd: 0 };

test("there is no context usage before the first update, and a cost alone counts as usage at 0%", () => {
  assert.equal(contextUsage(noContext).hasUsage, false);
  const costed = contextUsage({ ...noContext, costUsd: 0.0001 });
  assert.deepEqual([costed.hasUsage, costed.percent], [true, 0]);
});

test("context use is a rounded percent held to 0-100, and both cache counts add up", () => {
  const percent = (contextPercent) => contextUsage({ ...noContext, contextPercent }).percent;
  assert.deepEqual([0.42, 1.5, -0.4].map(percent), [42, 100, 0]);
  assert.equal(contextUsage({ ...noContext, cacheReadTokens: 500, cacheCreationTokens: 100 }).usage.cacheTokens, 600);
});
test("an all-zero turn shows nothing", () => {
  const usage = { inputTokens: 0, outputTokens: 0, cacheReadTokens: 0, cacheCreationTokens: 0, costUsd: 0, contextTokens: 0, contextPercent: 0 };
  assert.equal(hasTurnUsage(usage), false);
});
