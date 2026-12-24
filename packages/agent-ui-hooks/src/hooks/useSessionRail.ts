import { useCallback, useEffect, useState } from "react";
import type { SubAgentState } from "@rightkit/agent-ui-core/hooks/useSubAgents";
import {
  getDeliveryStatus,
  getSessionAgentRoster,
  killExecutionProcess,
  listExecutionProcesses,
} from "@rightkit/agent-ui-core/lib/daemon";
import { reportFailure } from "@rightkit/agent-ui-core/lib/failures";
import { formatCost } from "@rightkit/agent-ui-core/lib/usage/usageProjection";
import type {
  DaemonConfig,
  DeliveryPushState,
  GoalSnapshotV1,
  SessionAgentRoster,
  SessionGoal,
  TaskNode,
} from "@rightkit/agent-ui-core/lib/types";
import type { ExecutionProcessRow } from "@rightkit/agent-ui-core/lib/types/execution";

const POLL_MS = 5000;
const DONE_STATES = ["done", "completed", "complete", "verified"];
const PROVEN_STATES = ["verified", "passed"];

export type RailProcess = ExecutionProcessRow;

export function formatElapsed(ms: number, short = false): string {
  const minutes = Math.max(0, Math.floor(ms / 60000));
  if (minutes < 1) return `${Math.max(0, Math.floor(ms / 1000))}s`;
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  if (hours >= 24) return `${Math.floor(hours / 24)}d`;
  return short ? `${hours}h` : `${hours}h ${minutes % 60}m`;
}

export function projectName(root: string): string {
  return (
    root
      .replace(/[\\/]+$/, "")
      .split(/[\\/]/)
      .pop() || root
  );
}

/** The engine's host name, and whether it is this computer. Null without a readable URL. */
export function engineHost(config: DaemonConfig | null): { local: boolean; host: string } | null {
  if (!config?.url) return null;
  try {
    const host = new URL(config.url).hostname;
    return { local: host === "localhost" || host === "127.0.0.1" || host === "[::1]" || host === "::1", host };
  } catch {
    return null;
  }
}

export function processRunningMs(process: ExecutionProcessRow, now: number): number | null {
  return typeof process.runningSeconds === "number"
    ? process.runningSeconds * 1000
    : typeof process.startedAtNs === "number"
      ? now - process.startedAtNs / 1e6
      : null;
}

export interface DoneRow {
  key: string;
  text: string;
  hint: string;
  done: boolean;
  proven: boolean;
  tone: "go" | "you" | "stop" | "ring";
}

export function doneRows(tasks: TaskNode[], live: GoalSnapshotV1 | null): DoneRow[] {
  if (tasks.length > 0) {
    return tasks.map((task) => ({
      key: task.id,
      text: task.doneWhen?.trim() || task.title,
      hint: task.title,
      done: task.state === "done",
      proven: false,
      tone:
        task.state === "failed"
          ? "stop"
          : needsUser(task) || task.state === "blocked" || task.state === "escalated"
            ? "you"
            : task.state === "inProgress"
              ? "go"
              : "ring",
    }));
  }
  return (live?.steps ?? [])
    .filter((step) => step.label)
    .map((step) => ({
      key: step.id,
      text: step.label,
      hint: step.label,
      done: DONE_STATES.includes(step.state),
      proven: PROVEN_STATES.includes(step.verificationState),
      tone: "ring",
    }));
}

function needsUser(task: TaskNode): boolean {
  return task.state === "inProgress" && (task.openQuestions?.length ?? 0) > 0;
}

export function useRunningProcesses(
  config: DaemonConfig | null,
  workspaceRoot: string,
  sessionId: string | null | undefined,
) {
  const [processes, setProcesses] = useState<RailProcess[]>([]);
  const [now, setNow] = useState(() => Date.now());
  const refresh = useCallback(async () => {
    if (!config || (!workspaceRoot && !sessionId)) {
      setProcesses([]);
      return;
    }
    try {
      const response = sessionId
        ? await listExecutionProcesses(config, undefined, {
            sessionId,
            includeChildren: true,
            runningOnly: true,
          })
        : await listExecutionProcesses(config, workspaceRoot);
      setProcesses(response.processes.filter((p) => p.live && p.status === "running"));
    } catch {
      reportFailure("session_rail_processes_poll");
    }
    setNow(Date.now());
  }, [config, workspaceRoot, sessionId]);
  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), POLL_MS);
    return () => window.clearInterval(timer);
  }, [refresh]);
  return { processes, now, refresh };
}

export function useAgentRoster(
  config: DaemonConfig | null,
  sessionId: string | null | undefined,
  agentCount: number,
) {
  const [roster, setRoster] = useState<{
    sessionId: string;
    agentCount: number;
    roster: SessionAgentRoster;
  } | null>(null);
  useEffect(() => {
    if (!config || !sessionId) return;
    let cancelled = false;
    const load = () =>
      void getSessionAgentRoster(config, sessionId)
        .then((next) => {
          if (!cancelled) setRoster({ sessionId, agentCount, roster: next });
        })
        .catch(() => {
          reportFailure("session_rail_agents_poll");
        });
    load();
    const timer = window.setInterval(load, POLL_MS);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [config, sessionId, agentCount]);
  return roster && roster.sessionId === sessionId ? roster.roster : null;
}

export function useDeliveryPush(
  config: DaemonConfig | null,
  workspaceRoot: string,
  changeCount: number,
): DeliveryPushState | null {
  const [state, setState] = useState<{
    root: string;
    changeCount: number;
    push: DeliveryPushState | null;
  } | null>(null);
  useEffect(() => {
    if (!config || !workspaceRoot.trim()) return;
    let cancelled = false;
    const load = () =>
      void getDeliveryStatus(config, workspaceRoot)
        .then((snapshot) => {
          if (!cancelled) setState({ root: workspaceRoot, changeCount, push: snapshot.push ?? null });
        })
        .catch(() => {
          reportFailure("session_rail_delivery_poll");
        });
    load();
    const timer = window.setInterval(load, 15000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [config, workspaceRoot, changeCount]);
  return state && state.root === workspaceRoot ? state.push : null;
}

export function agentElapsed(agent: SubAgentState, now: number): number {
  if (agent.status === "running") return Math.max(agent.elapsedMs ?? 0, now - agent.startedAt);
  return agent.elapsedMs ?? 0;
}

export function useProcessStop(config: DaemonConfig | null, refresh: () => Promise<void>) {
  const [stopNote, setStopNote] = useState<string | null>(null);
  useEffect(() => {
    if (!stopNote) return;
    const timer = window.setTimeout(() => setStopNote(null), 6000);
    return () => window.clearTimeout(timer);
  }, [stopNote]);
  const kill = async (id: string) => {
    if (!config) return;
    try {
      const response = await killExecutionProcess(config, id);
      setStopNote(response.detail?.trim() || null);
    } catch {
      reportFailure("session_rail_process_stop");
    }
    await refresh();
  };
  return { stopNote, kill };
}

export interface SessionRailSummaryInput {
  tasks: TaskNode[];
  goal: GoalSnapshotV1 | null;
  sessionGoal: SessionGoal | null;
  goalStatus?: string;
  firstRequest?: string | null;
  contextPercent: number;
  roster: SessionAgentRoster | null;
  costUsd?: number;
  title?: string | null;
  workspaceRoot: string;
  changes: readonly { additions: number; deletions: number }[];
}

export function projectSessionRail(input: SessionRailSummaryInput) {
  const { goal, sessionGoal, roster, costUsd, changes } = input;
  const checks = doneRows(input.tasks.filter((task) => task.category === "todo"), goal);
  return {
    percent: Math.round(Math.max(0, Math.min(1, input.contextPercent)) * 100),
    goalText: sessionGoal?.text ?? goal?.objective ?? input.goalStatus ?? (input.firstRequest?.trim() || null),
    checks,
    doneChecks: checks.filter((check) => check.done).length,
    goalStatusLine: [
      sessionGoal?.status ?? goal?.status,
      sessionGoal?.phase,
      sessionGoal && sessionGoal.stepsTotal > 0
        ? `${sessionGoal.stepsDone} of ${sessionGoal.stepsTotal} steps`
        : null,
      goal && goal.completionPercent !== null ? `${Math.round(goal.completionPercent)}%` : null,
    ]
      .filter(Boolean)
      .join(" · "),
    goalNow: sessionGoal?.now ?? goal?.now ?? null,
    goalNext: sessionGoal?.next ?? goal?.next ?? null,
    spent:
      roster && roster.totalCostUsd !== null
        ? `${formatCost(roster.totalCostUsd)}${roster.costKnown ? "" : "+"}`
        : costUsd !== undefined && costUsd > 0
          ? `$${costUsd.toFixed(2)}`
          : null,
    title: input.title?.trim() || projectName(input.workspaceRoot),
    additions: changes.reduce((total, entry) => total + entry.additions, 0),
    deletions: changes.reduce((total, entry) => total + entry.deletions, 0),
    rosterById: new Map((roster?.agents ?? []).map((row) => [row.subSessionId, row])),
  };
}

/** The session's own tasks, or the task graph while it has none. */
export function railTasks<T>(tasks: readonly T[], taskGraph: readonly T[] | null | undefined) {
  return tasks.length > 0 ? tasks : (taskGraph ?? []);
}
