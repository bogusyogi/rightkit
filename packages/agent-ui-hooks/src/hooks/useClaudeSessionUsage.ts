import { useEffect, useState } from "react";
import { readClaudeSessionUsage, type ClaudeSessionUsage } from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

interface SessionCounters {
  sessionCostUsd: number;
  contextPercent: number;
  usageContextTokens: number;
}

/** The driver's own figures win over the engine's counters wherever it reports one. */
export function preferClaudeUsage<Counters extends SessionCounters>(claude: ClaudeSessionUsage, counters: Counters): Counters {
  return {
    ...counters,
    sessionCostUsd: claude.costUsd ?? counters.sessionCostUsd,
    contextPercent: claude.contextPercent ?? counters.contextPercent,
    usageContextTokens: claude.contextTokens ?? counters.usageContextTokens,
  };
}

export function useClaudeSessionUsage(
  config: DaemonConfig | null,
  sessionId: string | null,
  enabled: boolean,
  working: boolean,
): ClaudeSessionUsage {
  const [usage, setUsage] = useState<{ sessionId: string; value: ClaudeSessionUsage } | null>(null);

  useEffect(() => {
    if (!config || !sessionId || !enabled || working) return;
    let cancelled = false;
    void readClaudeSessionUsage(config, sessionId)
      .then((value) => {
        if (!cancelled) setUsage({ sessionId, value });
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [config, sessionId, enabled, working]);

  return enabled && usage && usage.sessionId === sessionId ? usage.value : {};
}
