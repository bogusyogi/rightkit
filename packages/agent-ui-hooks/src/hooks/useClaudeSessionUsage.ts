import { useEffect, useState } from "react";
import { readClaudeSessionUsage, type ClaudeSessionUsage } from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";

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
