/** The keys the execution store holds while one of its actions runs, and what they mean to a screen. */
export type ExecutionBackendAction = "doctor" | "default" | "enabled" | "limits" | "network";

export const EXECUTION_LIST_KEY = "list";
export const SANDBOX_TIER_KEY = "sandbox-tier";

export function backendActionKey(action: ExecutionBackendAction, backendId: string): string {
  return `${action}:${backendId}`;
}

export function executionPendingState(pendingId: string | null) {
  return {
    refreshing: pendingId === EXECUTION_LIST_KEY,
    sandboxTierPending: pendingId === SANDBOX_TIER_KEY,
  };
}

export function backendPendingState(pendingId: string | null, backendId: string) {
  const running = (action: ExecutionBackendAction) => pendingId === backendActionKey(action, backendId);
  return {
    doctorPending: running("doctor"),
    defaultPending: running("default"),
    enabledPending: running("enabled"),
    limitsPending: running("limits"),
    networkPending: running("network"),
  };
}
