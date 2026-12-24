import { useSessionEvents } from "@rightkit/agent-ui-hooks/hooks/useSessionEvents";
import type { useSessionList } from "@rightkit/agent-ui-hooks/hooks/useSessionList";
import { withSessionTitle } from "@rightkit/agent-ui-core/lib/sessionTitle";
import {
  noteApprovalEvent,
  noteSessionWorking,
  useSessionAttentionStore,
} from "@rightkit/agent-ui-core/state/sessionAttentionStore";
import type { HealthResponse } from "@rightkit/agent-ui-core/lib/types";
import { usePermissionsStore } from "../../state/permissionsStore.js";

type SessionEventOptions = Parameters<typeof useSessionEvents>[0];

export interface AppSessionEventOptions
  extends Omit<
    SessionEventOptions,
    "isConnected" | "onApprovalEvent" | "onLoadPermissionDenials" | "onSessionTitleUpdated" | "onWorking" | "onRunFailed"
  > {
  health: HealthResponse | null;
  applyApprovalEvent: SessionEventOptions["onApprovalEvent"];
  setSessions: ReturnType<typeof useSessionList>["setSessions"];
  setIsWorking: (working: boolean) => void;
}

/**
 * The open session's event stream, and which stores each event also reaches: approvals and working state are noted
 * for the attention list, a failed run marks its session, a new title renames the row and permission denials reload.
 */
export function useAppSessionEvents({
  health,
  applyApprovalEvent,
  setSessions,
  setIsWorking,
  ...options
}: AppSessionEventOptions) {
  const { config, sessionId, onStatus } = options;
  return useSessionEvents({
    ...options,
    isConnected: Boolean(health?.ok),
    onApprovalEvent: (event) => {
      applyApprovalEvent(event);
      noteApprovalEvent(event);
    },
    onLoadPermissionDenials: () => usePermissionsStore.getState().loadDenials(config, sessionId, onStatus),
    onSessionTitleUpdated: (updatedId, title) => {
      setSessions((rows) => withSessionTitle(rows, updatedId, title));
    },
    onWorking: (working, eventSessionId) => {
      setIsWorking(working);
      noteSessionWorking(working, eventSessionId, sessionId);
    },
    onRunFailed: (eventSessionId) => {
      useSessionAttentionStore.getState().markFailed(eventSessionId);
    },
  });
}
