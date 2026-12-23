import { useEffect, useState } from "react";
import { getSessionAgentRoster } from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig, ProtocolEvent, SessionAgentRow } from "@rightkit/agent-ui-core/lib/types";

export type RunRoster = ReadonlyMap<string, SessionAgentRow>;

export function useRunRoster(
  config: DaemonConfig | null | undefined,
  sessionId: string | null | undefined,
  events: ProtocolEvent[],
  enabled: boolean,
): RunRoster {
  const [loaded, setLoaded] = useState<{
    sessionId: string;
    revision: number;
    rows: RunRoster;
  } | null>(null);
  const revision = events.filter(
    (event) => event.$kind === "subAgentSpawned" || event.$kind === "subAgentCompleted",
  ).length;
  useEffect(() => {
    if (!config || !sessionId || !enabled) return;
    let cancelled = false;
    getSessionAgentRoster(config, sessionId)
      .then((roster) => {
        if (cancelled) return;
        setLoaded({
          sessionId,
          revision,
          rows: new Map(roster.agents.map((row) => [row.subSessionId, row])),
        });
      })
      .catch(() => {
        if (!cancelled) setLoaded(null);
      });
    return () => {
      cancelled = true;
    };
  }, [config, sessionId, enabled, revision]);
  return loaded && loaded.sessionId === sessionId ? loaded.rows : new Map();
}
