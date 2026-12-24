import { test } from "node:test";
import assert from "node:assert/strict";
import { formatAgentElapsed, formatAgentTokens } from "../dist/hooks/useBackgroundTasks.js";

test("tokens read whole, then in thousands and millions", () => {
  assert.deepEqual([299.9, 1500, 2_500_000, -5, Number.NaN, undefined].map(formatAgentTokens), ["299", "1.5k", "2.5M", "0", "0", "0"]);
});

test("elapsed time shows hours unless the host keeps counting in minutes", () => {
  assert.deepEqual([5, 108, 4500].map((seconds) => formatAgentElapsed(seconds)), ["5s", "1m 48s", "1h 15m 00s"]);
  assert.deepEqual([59.5, 108, 4500, -1, Number.NaN].map((seconds) => formatAgentElapsed(seconds, { hours: false })), ["59s", "1m 48s", "75m 00s", "0s", "0s"]);
});
