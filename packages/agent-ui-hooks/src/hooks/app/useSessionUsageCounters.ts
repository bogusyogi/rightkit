import { useCallback, useState } from "react";

export interface SessionUsageReport {
  costUsd: number;
  contextPercent?: number | null;
  promptTokens?: number | null;
  completionTokens?: number | null;
  contextTokens?: number | null;
  cacheReadTokens?: number | null;
  cacheCreationTokens?: number | null;
}

/** Cost, context and token counters of the open session. */
export function useSessionUsageCounters() {
  const [sessionCostUsd, setSessionCostUsd] = useState(0);
  const [contextPercent, setContextPercent] = useState(0);
  const [usagePromptTokens, setUsagePromptTokens] = useState(0);
  const [usageCompletionTokens, setUsageCompletionTokens] = useState(0);
  const [usageContextTokens, setUsageContextTokens] = useState(0);
  const [cacheReadTokens, setCacheReadTokens] = useState(0);
  const [usageCacheCreationTokens, setUsageCacheCreationTokens] = useState(0);
  /** Clears the token counters when a session starts; the cost is left as it is. */
  const resetTokenUsage = useCallback(() => {
    setContextPercent(0);
    setUsagePromptTokens(0);
    setUsageCompletionTokens(0);
    setUsageContextTokens(0);
    setCacheReadTokens(0);
    setUsageCacheCreationTokens(0);
  }, []);
  const applyUsage = useCallback((usage: SessionUsageReport) => {
    setSessionCostUsd(usage.costUsd);
    setContextPercent(usage.contextPercent ?? 0);
    setUsagePromptTokens(usage.promptTokens ?? 0);
    setUsageCompletionTokens(usage.completionTokens ?? 0);
    setUsageContextTokens(usage.contextTokens ?? 0);
    setCacheReadTokens(usage.cacheReadTokens ?? 0);
    setUsageCacheCreationTokens(usage.cacheCreationTokens ?? 0);
  }, []);
  return {
    sessionCostUsd,
    setSessionCostUsd,
    contextPercent,
    setContextPercent,
    usagePromptTokens,
    setUsagePromptTokens,
    usageCompletionTokens,
    setUsageCompletionTokens,
    usageContextTokens,
    setUsageContextTokens,
    cacheReadTokens,
    setCacheReadTokens,
    usageCacheCreationTokens,
    setUsageCacheCreationTokens,
    resetTokenUsage,
    applyUsage,
  };
}
