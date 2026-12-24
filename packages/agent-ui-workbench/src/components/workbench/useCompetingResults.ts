import { useEffect, useState } from "react";
import { commands } from "@rightkit/agent-ui-core/host/commands";
import { hostCall } from "@rightkit/agent-ui-core/lib/hostCall";
import type { CompetingResults, CompetingSolution } from "@rightkit/agent-ui-core/lib/types/execution";

export type { CompetingResults, CompetingSolution };

export interface CompetingResultsClient {
  results(taskId: string): Promise<CompetingResults>;
}

/** The host app's command for the ranked solutions of a competing task. */
export const hostCompetingResultsClient: CompetingResultsClient = {
  results: (taskId) => hostCall(() => commands.orchestration_competing_results({ taskId })),
};

/** Loads the ranked solutions of one competing task. */
export function useCompetingResults(client: CompetingResultsClient, taskId: string) {
  const [results, setResults] = useState<CompetingResults | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    setResults(null);
    setError(null);
    client
      .results(taskId)
      .then((value) => {
        if (!cancelled) setResults(value);
      })
      .catch((reason: unknown) => {
        if (!cancelled) setError(reason instanceof Error ? reason.message : String(reason));
      });
    return () => {
      cancelled = true;
    };
  }, [client, taskId]);
  return { results, error } as const;
}
