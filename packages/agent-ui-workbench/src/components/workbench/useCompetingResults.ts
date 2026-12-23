import { useEffect, useState } from "react";

export interface CompetingSolution {
  workerId: string;
  rank: number | null;
  testsPassed: number;
  testsFailed: number;
  evidenceRefs: string[];
  integrated: boolean;
}

export interface CompetingResults {
  taskId: string;
  baseRef: string;
  solutions: CompetingSolution[];
}

export interface CompetingResultsClient {
  results(taskId: string): Promise<CompetingResults>;
}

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
