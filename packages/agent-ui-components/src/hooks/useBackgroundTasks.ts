import type { SubAgentState } from "@rightkit/agent-ui-core/hooks/useSubAgents";
import { useEffect, useMemo, useState } from "react";

const LIVENESS_GRACE_MS = 5_000;

export type AgentOutcome = "running" | "cancelled" | "succeeded" | "failed" | "finished";

export function agentOutcome(agent: SubAgentState): AgentOutcome {
  if (agent.status === "running") return "running";
  if (agent.status === "cancelled") return "cancelled";
  if (agent.success === true) return "succeeded";
  return agent.success === false ? "failed" : "finished";
}

export function agentNeedsAttention(agent: SubAgentState): boolean {
  return agent.status === "completed" && agent.success === false;
}

export function isAgentStale(agent: SubAgentState, now: number): boolean {
  return (
    agent.status === "running" &&
    agent.lastUpdatedAt !== undefined &&
    now - agent.lastUpdatedAt >= LIVENESS_GRACE_MS
  );
}

/** A running agent with no recent roster update is stale; any other is either live or over. */
export function agentLiveness(agent: SubAgentState, now: number): "stale" | "live" | "terminal" {
  if (isAgentStale(agent, now)) return "stale";
  return agent.status === "running" ? "live" : "terminal";
}

export function agentTotalTokens(agent: Pick<SubAgentState, "tokensIn" | "tokensOut">): number {
  return (agent.tokensIn ?? 0) + (agent.tokensOut ?? 0);
}

export function agentElapsedSeconds(agent: SubAgentState, now: number): number {
  const reported = agent.elapsedMs ?? 0;
  const locallyElapsed = agent.status === "running" ? now - agent.startedAt : 0;
  return Math.max(0, Math.floor(Math.max(reported, locallyElapsed) / 1000));
}

/** A token count as whole tokens, then `k` and `M`. A count that is not a positive number reads as "0". */
export function formatAgentTokens(value: number | undefined): string {
  const n = Number.isFinite(value) ? Math.max(0, Math.floor(value as number)) : 0;
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
}

/** Elapsed whole seconds. With `hours: false` the minutes keep counting past sixty. */
export function formatAgentElapsed(seconds: number, { hours = true }: { hours?: boolean } = {}): string {
  const total = Number.isFinite(seconds) ? Math.max(0, Math.floor(seconds)) : 0;
  if (total < 60) return `${total}s`;
  const wholeHours = hours ? Math.floor(total / 3600) : 0;
  const minutes = Math.floor(total / 60) - wholeHours * 60;
  const tail = `${minutes}m ${String(total % 60).padStart(2, "0")}s`;
  return wholeHours > 0 ? `${wholeHours}h ${tail}` : tail;
}

/** Running and finished split, row expansion and the clock that ticks while any agent runs. */
export function useBackgroundTasks(agents: SubAgentState[]) {
  const [showFinished, setShowFinished] = useState(false);
  const [expandedAgents, setExpandedAgents] = useState<Set<string>>(() => new Set());
  const [now, setNow] = useState(() => Date.now());
  const running = useMemo(() => agents.filter((agent) => agent.status === "running"), [agents]);
  useEffect(() => {
    if (running.length === 0) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1_000);
    return () => window.clearInterval(timer);
  }, [running.length]);
  const finished = useMemo(() => agents.filter((agent) => agent.status !== "running"), [agents]);
  const toggleAgent = (id: string) => {
    setExpandedAgents((current) => {
      const next = new Set(current);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };
  /** Stopping them all is offered only when there is more than one to stop. */
  const canStopAll = running.length > 1;
  return { running, finished, showFinished, setShowFinished, expandedAgents, toggleAgent, now, canStopAll };
}
