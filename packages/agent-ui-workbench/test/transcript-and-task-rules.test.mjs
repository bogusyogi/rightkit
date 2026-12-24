import { test } from "node:test";
import assert from "node:assert/strict";
import { transcriptChip } from "../dist/components/workbench/transcriptEvents.js";
import { stepBucketQuantity, summarizeSteps } from "../dist/components/workbench/stepDisclosure.js";
import { taskMetaFacts, taskShellFacts } from "../dist/components/workbench/taskState.js";
import { goalVerificationState } from "../dist/components/workbench/sessionRules.js";

const wording = {
  approved: "yes",
  rejected: "no",
  usage: "used",
  usageTokens: (p, c) => `${p}/${c}`,
  route: (role, model) => `${role}>${model}`,
  routeDetail: (tier, hash) => `${tier}#${hash}`,
};

test("routing, approval and usage events become chips; other events do not", () => {
  assert.deepEqual(transcriptChip({ $kind: "toolApprovalResolved", approved: false, toolCallId: "c1" }, wording), { modelId: "no", tier: "c1" });
  assert.deepEqual(transcriptChip({ $kind: "usageUpdated", costUsd: 1, promptTokens: 2, completionTokens: 3 }, wording), { modelId: "used", cost: 1, tier: "2/3" });
  assert.equal(transcriptChip({ $kind: "runFailed" }, wording), null);
});

test("steps are counted by the larger of calls and results, edits by file", () => {
  const summary = summarizeSteps({ toolCalls: [{ id: "a", name: "shell", argumentsJson: "{}" }], toolResults: [] });
  assert.equal(summary.toolCount, 1);
  assert.equal(summary.failedTotal, 0);
  assert.equal(summary.duration, null);
  assert.equal(stepBucketQuantity({ kind: "edit", count: 3, editedFiles: 2 }), 2);
  assert.equal(stepBucketQuantity({ kind: "run", count: 3, editedFiles: 0 }), 3);
});

test("a task names its owner, its source and what is known about its process", () => {
  const words = { persisted: "saved", live: "live", task: "task" };
  assert.deepEqual(taskMetaFacts({ category: "build", source: "workspace-record" }, words), ["build", "saved"]);
  assert.deepEqual(taskMetaFacts({ source: "session-taskgraph" }, words), ["live"]);
  assert.deepEqual(
    taskShellFacts({ shellId: "s1", canStop: true, canPollOutput: false }, { stoppable: "stop", storedOutput: "stored" }),
    ["s1", "stop", "stored"],
  );
});

test("an unsettled goal check reads as unverified", () => {
  assert.equal(goalVerificationState("failed"), "failed");
  assert.equal(goalVerificationState("running"), "unverified");
});
