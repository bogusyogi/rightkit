import { useEffect, useState } from "react";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import { ENABLE_READINESS_PANEL, getReadiness, type ReadinessSnapshot } from "@rightkit/agent-ui-core/lib/daemon";

export function useReadinessSnapshot(config: DaemonConfig | null): ReadinessSnapshot | null {
  const [snapshot, setSnapshot] = useState<ReadinessSnapshot | null>(null);

  useEffect(() => {
    if (!ENABLE_READINESS_PANEL || !config) {
      setSnapshot(null);
      return;
    }
    let cancelled = false;
    getReadiness(config)
      .then((next) => {
        if (!cancelled) setSnapshot(next);
      })
      .catch(() => {
        if (!cancelled) setSnapshot(null);
      });
    return () => {
      cancelled = true;
    };
  }, [config]);

  return snapshot;
}
