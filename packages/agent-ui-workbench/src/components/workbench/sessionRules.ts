/** A queued message can steer the running turn only when it is plain text. */
export function queuedMessageSteers(
  working: boolean,
  message: { attachments?: readonly unknown[] | null; references?: readonly unknown[] | null },
): boolean {
  return working && !message.attachments?.length && !message.references?.length;
}

/** The execution backend or workspace worth showing; null for plain local execution. */
export function describeExecutionTarget(
  executionBackend?: string | null,
  executionWorkspaceId?: string | null,
) {
  const backend = executionBackend?.trim() || null;
  const workspaceId = executionWorkspaceId?.trim() || null;
  if ((!backend || backend === "local") && !workspaceId) return null;
  return {
    backend,
    workspaceId,
    label: backend && backend !== "local" ? backend : (workspaceId ?? "runtime"),
  };
}

/** How a goal check ended; anything the engine has not settled reads as unverified. */
export function goalVerificationState(value: string): "verified" | "failed" | "cancelled" | "unverified" {
  return value === "verified" || value === "failed" || value === "cancelled" ? value : "unverified";
}

/** Any strategy but multi-agent is shown as direct. */
export function dispatchKind(strategy: string): "multi-agent" | "direct" {
  return strategy === "multi-agent" ? "multi-agent" : "direct";
}
