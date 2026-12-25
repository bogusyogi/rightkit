import { useEffect, useMemo, useRef, useState } from "react";
import type { SubAgentState } from "@rightkit/agent-ui-core/hooks/useSubAgents";
import type { GoalSnapshotV1 } from "@rightkit/agent-ui-core/lib/types";
import { agentTotalTokens } from "../../../hooks/useBackgroundTasks.js";

const VISIBLE_AGENT_LIMIT = 5;

export type AgentOutcome = "running" | "cancelled" | "failed" | "succeeded";

export function agentOutcome(agent: SubAgentState): AgentOutcome {
  if (agent.status === "running") return "running";
  if (agent.status === "cancelled") return "cancelled";
  return agent.success === false ? "failed" : "succeeded";
}

/** What the goal's run control does: only an active goal pauses and only a paused one resumes. */
export function goalRunAction(status: string | undefined): "pause" | "resume" | null {
  if (status === "active") return "pause";
  return status === "paused" ? "resume" : null;
}

/** Sub-agent activity is shown only while the session is working. */
export function shownAgents<Agent>(agents: Agent[], isWorking: boolean): Agent[] {
  return isWorking ? agents : [];
}

/** Agent and goal activity: running set, token total, live elapsed clock and goal editing. */
export function useActivityStack({
  agents,
  goal,
  onEditGoal,
}: {
  agents: SubAgentState[];
  goal: GoalSnapshotV1 | null;
  onEditGoal: (text: string) => void;
}) {
  const [agentsExpanded, setAgentsExpanded] = useState(false);
  const [goalExpanded, setGoalExpanded] = useState(false);
  const [editingGoal, setEditingGoal] = useState(false);
  const [goalDraft, setGoalDraft] = useState(goal?.objective ?? "");
  const [now, setNow] = useState(Date.now());
  const goalInputRef = useRef<HTMLInputElement>(null);
  const running = useMemo(() => agents.filter((agent) => agent.status === "running"), [agents]);
  const totalTokens = useMemo(
    () => agents.reduce((total, agent) => total + agentTotalTokens(agent), 0),
    [agents],
  );

  useEffect(() => setGoalDraft(goal?.objective ?? ""), [goal?.objective]);
  useEffect(() => {
    if (goal?.status !== "active") return;
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [goal?.status]);
  useEffect(() => {
    if (editingGoal) goalInputRef.current?.focus();
  }, [editingGoal]);

  const elapsedMinutes = goal ? Math.max(0, Math.floor((now - Date.parse(goal.startedAt)) / 60_000)) : 0;
  const saveGoal = () => {
    const text = goalDraft.trim();
    if (!text) return;
    onEditGoal(text);
    setEditingGoal(false);
  };

  return {
    agentsExpanded,
    setAgentsExpanded,
    goalExpanded,
    setGoalExpanded,
    editingGoal,
    setEditingGoal,
    goalDraft,
    setGoalDraft,
    now,
    elapsedMinutes,
    goalAction: goalRunAction(goal?.status),
    goalInputRef,
    running,
    totalTokens,
    saveGoal,
    /** A blank goal is not saved. */
    canSaveGoal: Boolean(goalDraft.trim()),
    /** The summary lists the first few agents only. */
    visibleAgents: agents.slice(0, VISIBLE_AGENT_LIMIT),
  };
}
