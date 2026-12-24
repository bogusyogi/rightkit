import type { DriverKind, ExternalDriverKind } from "@rightkit/agent-ui-core/lib/types";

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

/** Which external-conductor surfaces a session has; only Claude reports a sign-in method and a harness. */
export function driverSurfaces(driverKind: DriverKind | null | undefined): {
  external: ExternalDriverKind | null;
  authMethod: boolean;
  harnessStatus: boolean;
  claudeUsage: boolean;
} {
  return {
    external: driverKind && driverKind !== "native" ? driverKind : null,
    authMethod: driverKind === "claude",
    harnessStatus: driverKind === "claude",
    claudeUsage: driverKind === "claude",
  };
}

/** The value a session badge shows: trimmed, or null when there is nothing to show. */
export function sessionBadgeValue(value: string | null | undefined): string | null {
  return value?.trim() || null;
}

/** What a return digest has to say; null hides it, with no summary held and none to ask for. */
export function awaySummaryState(
  summary: { hasActivity: boolean } | null | undefined,
  available: boolean,
): "updates" | "ready" | "quiet" | null {
  if (!summary && !available) return null;
  if (summary?.hasActivity) return "updates";
  return available ? "ready" : "quiet";
}

/** How a goal check ended; anything the engine has not settled reads as unverified. */
export function goalVerificationState(value: string): "verified" | "failed" | "cancelled" | "unverified" {
  return value === "verified" || value === "failed" || value === "cancelled" ? value : "unverified";
}

/** Any strategy but multi-agent is shown as direct. */
export function dispatchKind(strategy: string): "multi-agent" | "direct" {
  return strategy === "multi-agent" ? "multi-agent" : "direct";
}
