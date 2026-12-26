import type { RoleRun, RunAgent, RunStep, RunVerdict } from "@rightkit/agent-ui-core/lib/runRoles";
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

/** What an agent has to show: its reply once it has one, else whether it is still working. */
export function agentProgress(agent: { summary?: string | null; state: string }): { reply: string | null; working: boolean } {
  const reply = agent.summary || null;
  return { reply, working: !reply && agent.state === "run" };
}

const VERDICT_LINE = /^\W*VERDICT:\W*(\w+).*$/im;
const CONFIDENCE_LINE = /^\W*CONFIDENCE:\W*?(\d*\.?\d+)[ \t]*(%|percent\b|\/[ \t]*(\d+))?.*$/im;

/** A bare value up to 1 is a fraction; `%`, "percent" or a larger bare value is a percentage; `9/10` is out of 10. */
function confidencePercent(summary: string): number | null {
  const [, value, unit, outOf] = CONFIDENCE_LINE.exec(summary) ?? [];
  if (value === undefined) return null;
  const stated = Number(value);
  const percent = outOf ? (stated / Number(outOf)) * 100 : unit || stated > 1 ? stated : stated * 100;
  return percent > 0 && percent <= 100 ? Math.round(percent) : null;
}

/** Splits an agent's reply into its verdict, stated confidence (percent) and remaining text. */
export function readReply(summary: string): {
  verdict: "approved" | "rejected" | null;
  confidencePercent: number | null;
  text: string;
} {
  const word = VERDICT_LINE.exec(summary)?.[1]?.toUpperCase();
  return {
    verdict:
      word === "APPROVE" || word === "PASS"
        ? "approved"
        : word === "REJECT" || word === "FAIL"
          ? "rejected"
          : null,
    confidencePercent: confidencePercent(summary),
    text: summary.replace(VERDICT_LINE, "").replace(CONFIDENCE_LINE, "").trim(),
  };
}

type RunIssue = RunVerdict["issues"][number];

/** `path:line message`, or the message alone when the issue names no file. */
export function issueLine(issue: RunIssue): string {
  if (!issue.filePath) return issue.message;
  return `${issue.filePath}${issue.line ? `:${issue.line}` : ""} ${issue.message}`;
}

export function issueKey(issue: RunIssue): string {
  return `${issue.tool}:${issue.filePath}:${issue.line ?? ""}:${issue.column ?? ""}:${issue.message}`;
}

export function sendBackText(verdict: RunVerdict, lead: string): string {
  const issues = verdict.issues.map((issue) => `- ${issueLine(issue)}`);
  return [lead, verdict.detail, ...issues].filter(Boolean).join("\n");
}

/** What a finished verdict offers: a refusal goes back to the coder, a pass can be delivered. */
export function verdictActions(kind: RunVerdict["kind"]) {
  return { offersActions: kind !== "fixing", sendBack: kind === "refused", deliver: kind === "passed" };
}

/** The check's issues belong to the sign-off step alone. */
export function stepIssues(run: RoleRun, step: RunStep): RunIssue[] {
  return step.role === "signoff" ? (run.check?.issues ?? []) : [];
}

/** The plan jury's text shows on the plan stage, under every role but the planner. */
export function stepPlanJury(run: RoleRun, step: RunStep): string | null {
  return step.stage === "plan" && step.role !== "planner" && run.planJury ? run.planJury : null;
}

export function uniqueToolNames(tools: readonly string[]): string[] {
  return [...new Set(tools)];
}
