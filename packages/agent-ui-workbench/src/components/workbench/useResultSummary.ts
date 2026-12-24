import { useEffect, useState } from "react";
import { getSessionAgentRoster } from "@rightkit/agent-ui-core/lib/daemon";
import { formatCost } from "@rightkit/agent-ui-core/lib/usage/usageProjection";
import { formatSpan, type ResultInfo } from "@rightkit/agent-ui-core/lib/turnSummary";
import { goalVerificationState } from "./sessionRules.js";

const REVIEW_ROLE = /review|audit|verif/i;

export interface RunReviewer {
  role: string;
  model: string | null;
}

/** The session's reviewing agent: null when it has none, undefined while unknown. */
export function useRunReviewer(
  config: Parameters<typeof getSessionAgentRoster>[0] | null | undefined,
  sessionId: string | null | undefined,
): RunReviewer | null | undefined {
  const [reviewer, setReviewer] = useState<RunReviewer | null | undefined>(undefined);
  useEffect(() => {
    if (!config || !sessionId) return;
    let cancelled = false;
    getSessionAgentRoster(config, sessionId)
      .then((roster) => {
        if (cancelled) return;
        const found = roster.agents.find((agent) => REVIEW_ROLE.test(agent.role));
        setReviewer(found ? { role: found.role, model: found.model ?? null } : null);
      })
      .catch(() => {
        if (!cancelled) setReviewer(undefined);
      });
    return () => {
      cancelled = true;
    };
  }, [config, sessionId]);
  return reviewer;
}

/**
 * What a result card offers. A goal check stands in for the reviewer, a reviewer that is not yet known is not shown,
 * the model names a reviewer before its role does, and the actions on changes are offered only when files changed.
 */
export function turnResultSections({
  goalVerification,
  reviewer,
  entries,
}: {
  goalVerification: string | null | undefined;
  reviewer: RunReviewer | null | undefined;
  entries: ReadonlyArray<{ additions: number; deletions: number }> | null | undefined;
}) {
  const goalCheck = goalVerification ? goalVerificationState(goalVerification) : null;
  const changed = entries ?? [];
  return {
    goalCheck,
    reviewedBy: goalCheck ? undefined : reviewer && { role: reviewer.role, name: reviewer.model ?? reviewer.role },
    changes: { files: changed.length, ...totalChanges(changed) },
    hasChanges: changed.length > 0,
  };
}

/** What a turn's test figure reads: a failure shows the runner's own words over the count. */
export function turnTestsReading(tests: { failed: number; passed: number; outcome: string; words?: string | null }) {
  const failed = turnTestsFailed(tests);
  return { failed, words: failed ? tests.words || null : null, count: failed ? tests.failed : tests.passed };
}

export function totalChanges(
  entries: ReadonlyArray<{ additions: number; deletions: number }>,
): { additions: number; deletions: number } {
  return {
    additions: entries.reduce((total, entry) => total + entry.additions, 0),
    deletions: entries.reduce((total, entry) => total + entry.deletions, 0),
  };
}

export function turnTestsFailed(
  tests: { failed: number; outcome: string } | null | undefined,
): boolean {
  return Boolean(tests && (tests.failed > 0 || tests.outcome === "failed"));
}

/** The turn's duration and cost, joined for the result header; empty when neither is known. */
export function turnResultMeta(result: ResultInfo): string {
  return [formatSpan(result.startedAt, result.endedAt), result.costUsd === null ? null : formatCost(result.costUsd)]
    .filter(Boolean)
    .join(" · ");
}
