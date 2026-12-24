import { test } from "node:test";
import assert from "node:assert/strict";
import { preferClaudeUsage } from "@rightkit/agent-ui-hooks/hooks/useClaudeSessionUsage";
import { engineState } from "@rightkit/agent-ui-hooks/hooks/useDaemonConnection";
import { hunkDecisionBlocked } from "@rightkit/agent-ui-hooks/components/workbench/useHunkDecisions";
import {
  isSessionEmpty,
  latestTurnTests,
  resultForGroup,
  toolResultCount,
} from "@rightkit/agent-ui-hooks/hooks/useWorkbenchDerivations";

test("health decides the engine state before the status words, and starting before stale", () => {
  assert.equal(engineState({ ok: true }, "Starting engine"), "connected");
  assert.equal(engineState({ ok: false }, " Reconnecting to stale engine "), "starting");
  assert.equal(engineState(null, "Data is STALE"), "stale");
  assert.equal(engineState(null, "Ready"), "down");
});

test("the driver's usage replaces only the counters it reports", () => {
  const counters = { sessionCostUsd: 2, contextPercent: 40, usageContextTokens: 900, usagePromptTokens: 7 };
  assert.deepEqual(preferClaudeUsage({ costUsd: 0, contextTokens: 100 }, counters), {
    sessionCostUsd: 0, contextPercent: 40, usageContextTokens: 100, usagePromptTokens: 7,
  });
});

test("only tool results count towards the changes refresh, and tests come from the last turn", () => {
  assert.equal(toolResultCount([{ $kind: "toolResultAdded" }, { $kind: "usageUpdated" }, { $kind: "toolResultAdded" }]), 2);
  assert.equal(latestTurnTests([]), null);
  assert.equal(latestTurnTests([{ tests: "first" }, { tests: "last" }]), "last");
});

test("a result shows under its own group once the agent has stopped", () => {
  const turns = { result: { toolCount: 1 }, resultGroupId: "g1" };
  assert.equal(resultForGroup(turns, "g1", false), turns.result);
  assert.equal(resultForGroup(turns, "g1", true), null);
  assert.equal(resultForGroup(turns, "g2", false), null);
});

test("a session with an approval, a goal or streaming text is not empty", () => {
  const empty = { messages: [], streamingText: "", pendingApproval: null, activeGoal: null };
  assert.equal(isSessionEmpty(empty), true);
  for (const part of [{ messages: [{}] }, { streamingText: "x" }, { pendingApproval: {} }, { activeGoal: {} }]) {
    assert.equal(isSessionEmpty({ ...empty, ...part }), false);
  }
});

test("a hunk takes no further decision while one is being applied", () => {
  assert.deepEqual(["pending", "approve", "error", undefined].map(hunkDecisionBlocked), [true, false, false, false]);
});
