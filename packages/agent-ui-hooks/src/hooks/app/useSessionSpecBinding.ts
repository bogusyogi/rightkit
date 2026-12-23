import { useCallback } from "react";
import { bindSessionSpec, clearSessionSpec } from "@rightkit/agent-ui-core/lib/daemon";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types";
import { messageOf } from "@rightkit/agent-ui-core/lib/utils";

/** Binds the selected spec to the open session, and removes that binding. */
export function useSessionSpecBinding({
  config,
  sessionId,
  selectedSpecId,
  refresh,
  setStatus,
}: {
  config: DaemonConfig | null;
  sessionId: string | null;
  selectedSpecId: string | null | undefined;
  refresh: (config: DaemonConfig) => Promise<unknown>;
  setStatus: (value: string) => void;
}) {
  const bindSelectedSpecToSession = useCallback(async () => {
    if (!config || !sessionId || !selectedSpecId) return;
    try {
      await bindSessionSpec(config, sessionId, selectedSpecId);
      await refresh(config);
      setStatus("Session bound to spec");
    } catch (err) {
      setStatus(messageOf(err, "Session spec bind failed"));
    }
  }, [config, refresh, selectedSpecId, sessionId, setStatus]);
  const clearSelectedSessionSpec = useCallback(async () => {
    if (!config || !sessionId) return;
    try {
      await clearSessionSpec(config, sessionId);
      await refresh(config);
      setStatus("Session spec binding cleared");
    } catch (err) {
      setStatus(messageOf(err, "Session spec clear failed"));
    }
  }, [config, refresh, sessionId, setStatus]);
  return { bindSelectedSpecToSession, clearSelectedSessionSpec };
}
