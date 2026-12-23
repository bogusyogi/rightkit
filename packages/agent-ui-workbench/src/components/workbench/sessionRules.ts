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
