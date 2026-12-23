import type { RunAgent } from "@rightkit/agent-ui-core/lib/runRoles";
import { formatSpan } from "@rightkit/agent-ui-core/lib/turnSummary";
import { formatCost } from "@rightkit/agent-ui-core/lib/usage/usageProjection";
import type { RunRoster } from "./useRunRoster.js";

export function stepModels(agents: RunAgent[], roster: RunRoster): string | null {
  const models = agents.map((agent) => roster.get(agent.id)?.model).filter(Boolean);
  return models.length > 0 ? [...new Set(models)].join(", ") : null;
}

export function stepSpan(agents: RunAgent[]): string | null {
  if (agents.length === 0 || agents.some((agent) => !agent.endedAt)) return null;
  const start = Math.min(...agents.map((agent) => Date.parse(agent.startedAt)));
  const end = Math.max(...agents.map((agent) => Date.parse(agent.endedAt ?? "")));
  if (!Number.isFinite(start) || !Number.isFinite(end)) return null;
  return formatSpan(new Date(start).toISOString(), new Date(end).toISOString());
}

export function agentsCost(agents: RunAgent[], roster: RunRoster): string | null {
  if (agents.length === 0) return null;
  let total = 0;
  for (const agent of agents) {
    const cost = roster.get(agent.id)?.costUsd;
    if (cost === null || cost === undefined) return null;
    total += cost;
  }
  return formatCost(total);
}

const VERDICT_LINE = /^\W*VERDICT:\W*(\w+).*$/im;
const CONFIDENCE_LINE = /^\W*CONFIDENCE:\W*([\d.]+).*$/im;

/** Splits an agent's reply into its verdict, stated confidence (percent) and remaining text. */
export function readReply(summary: string): {
  verdict: "approved" | "rejected" | null;
  confidencePercent: number | null;
  text: string;
} {
  const word = VERDICT_LINE.exec(summary)?.[1]?.toUpperCase();
  const confidence = Number(CONFIDENCE_LINE.exec(summary)?.[1]);
  return {
    verdict:
      word === "APPROVE" || word === "PASS"
        ? "approved"
        : word === "REJECT" || word === "FAIL"
          ? "rejected"
          : null,
    confidencePercent: confidence > 0 ? Math.round(confidence * 100) : null,
    text: summary.replace(VERDICT_LINE, "").replace(CONFIDENCE_LINE, "").trim(),
  };
}
