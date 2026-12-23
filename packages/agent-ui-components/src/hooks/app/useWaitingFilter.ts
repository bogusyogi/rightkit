import { useState } from "react";
import { useWaitingSessionIds } from "@rightkit/agent-ui-core/hooks/useWaitingSessionIds";

/** The sidebar's "only sessions waiting on you" filter. It switches off when nothing is waiting. */
export function useWaitingFilter(
  sessions: Parameters<typeof useWaitingSessionIds>[0],
  sidebarCollapsed: boolean,
  onToggleSidebar: () => void,
) {
  const waitingIds = useWaitingSessionIds(sessions);
  const [waitingOnly, setWaitingOnly] = useState(false);
  return {
    waitingCount: waitingIds.length,
    requested: waitingOnly,
    active: waitingOnly && waitingIds.length > 0,
    toggle: () => {
      if (sidebarCollapsed) onToggleSidebar();
      setWaitingOnly((only) => !only && waitingIds.length > 0);
    },
    showAll: () => setWaitingOnly(false),
  };
}
