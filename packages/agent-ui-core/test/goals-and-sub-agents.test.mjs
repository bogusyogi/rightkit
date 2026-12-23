import { test } from "node:test";
import assert from "node:assert/strict";
import { createElement, useState } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { useGoalManagement } from "@rightkit/agent-ui-core/hooks/useGoalManagement";
import { reduceSubAgents } from "@rightkit/agent-ui-core/hooks/useSubAgents";

test("goal progress for another session is ignored", () => {
  const progress = (session) => ({ $kind: "goalProgressUpdated", sessionId: session, seq: 1, createdAt: "", goalId: session });
  let api;
  renderToStaticMarkup(createElement(function Probe() {
    const [step, setStep] = useState(0);
    api = useGoalManagement({
      config: { url: "http://127.0.0.1:9", token: "fake-token" },
      sessionId: "alpha",
      formatError: String,
      onStatus: () => {},
    });
    if (step < 2) {
      api.applyGoalEvent(progress(step === 0 ? "alpha" : "beta"));
      setStep(step + 1);
    }
    return null;
  }));
  assert.equal(api.activeGoal.goalId, "alpha");
});

const running = { subSessionId: "sub-1", role: "auditor", taskTitle: "Audit", status: "running", startedAt: 1 };
const roster = (status) => ({
  $kind: "agentRosterUpdated",
  agents: [{ subSessionId: "sub-1", role: "auditor", status, toolUses: 3, lastTools: ["read_file"] }],
});

test("a failed roster row closes a stale running agent as unsuccessful", () => {
  const next = reduceSubAgents([running], roster("failed"), 2);
  assert.equal(next.length, 1);
  assert.deepEqual([next[0].status, next[0].success, next[0].toolUses], ["completed", false, 3]);
  assert.deepEqual(next[0].lastTools, ["read_file"]);
});

test("a done roster row closes a stale running agent as successful", () => {
  const next = reduceSubAgents([running], roster("done"), 2);
  assert.deepEqual([next[0].status, next[0].success], ["completed", true]);
});

test("an older running roster row does not reopen a finished agent", () => {
  const next = reduceSubAgents([{ ...running, status: "completed", success: false }], roster("running"), 2);
  assert.deepEqual([next[0].status, next[0].success], ["completed", false]);
});

test("a user-cancelled agent stays cancelled when its completion arrives later", () => {
  const cancelled = reduceSubAgents([running], { $kind: "subAgentCancelled", subSessionId: "sub-1", role: "auditor", cancelledBy: "user" }, 2);
  const next = reduceSubAgents(cancelled, { $kind: "subAgentCompleted", subSessionId: "sub-1", role: "auditor", success: false, summary: "interrupted" }, 3);
  assert.deepEqual([next[0].status, next[0].cancelledBy, next[0].summary], ["cancelled", "user", "interrupted"]);
});
