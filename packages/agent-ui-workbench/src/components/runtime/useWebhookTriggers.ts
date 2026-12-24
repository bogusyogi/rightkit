import { useState } from "react";
import { usePendingConfirm } from "@rightkit/agent-ui-core/hooks/usePendingConfirm";
import { scheduleIdFixed } from "./scheduleDraft.js";
import type { WebhookTrigger } from "@rightkit/agent-ui-core/lib/types";
import type { WebhookTriggerDraft } from "@rightkit/agent-ui-hooks/hooks/useRuntimeAggregates";

export function deliveryEndpoint(daemonUrl: string, trigger: WebhookTrigger): string {
  const base = daemonUrl.replace(/\/+$/, "");
  return `${base}/triggers/${encodeURIComponent(trigger.id)}/deliver/${trigger.provider}`;
}

export function formatAuditTime(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? value : date.toLocaleString();
}

export function recentDeliveries<Row>(audit: Row[]): Row[] {
  return audit.slice(-8).reverse();
}
export interface UseWebhookTriggersOptions {
  connected: boolean;
  loading: boolean;
  daemonUrl: string;
  pendingId: string | null;
  draft: WebhookTriggerDraft;
  onDelete: (id: string) => void;
}

/** A refresh needs a connection and no load in flight. */
export function canRefreshTriggers(connected: boolean, loading: boolean): boolean {
  return connected && !loading;
}

/** A trigger's id cannot change while it is edited or saved. */
export function triggerIdLocked(draft: { editingId?: string | null }, saving: boolean): boolean {
  return scheduleIdFixed(draft) || saving;
}

/** Pending-delete and copied state, the save rule and the endpoint copy of a webhook trigger panel. */
export function useWebhookTriggers({ connected, loading, daemonUrl, pendingId, draft, onDelete }: UseWebhookTriggersOptions) {
  const { pending: pendingDelete, ask: requestDelete, cancel: cancelDelete, confirm: confirmDelete } =
    usePendingConfirm<string>(onDelete);
  const [copiedId, setCopiedId] = useState<string | null>(null);
  const saving = pendingId === "create" || pendingId === `edit:${draft.editingId}`;
  const canSave =
    connected &&
    draft.workspaceRoot.trim().length > 0 &&
    draft.prompt.trim().length > 0 &&
    (Boolean(draft.editingId) || draft.secretEnv.trim().length > 0) &&
    !saving;

  const deleting = pendingId === `delete:${pendingDelete}`;
  const copyEndpoint = async (trigger: WebhookTrigger) => {
    try {
      await navigator.clipboard.writeText(deliveryEndpoint(daemonUrl, trigger));
      setCopiedId(trigger.id);
      window.setTimeout(() => setCopiedId(null), 1600);
    } catch {
      setCopiedId(null);
    }
  };

  return {
    canRefresh: canRefreshTriggers(connected, loading),
    idLocked: triggerIdLocked(draft, saving),
    pendingDelete,
    requestDelete,
    cancelDelete,
    confirmDelete,
    deleting,
    copiedId,
    saving,
    canSave,
    copyEndpoint,
  };
}

export function toTriggerProvider(value: string): "github" | "generic" {
  return value === "generic" ? "generic" : "github";
}

/** The session a delivery started, else the sender's delivery id. */
export function deliveryReference(row: { sessionId?: string | null; deliveryId?: string | null }): string | null {
  return row.sessionId || row.deliveryId || null;
}

export function isDeliveryAccepted(outcome: string): boolean {
  return outcome === "accepted";
}

/** Which action on a trigger is in flight. */
export function triggerRowState(pendingId: string | null, id: string) {
  return {
    toggling: pendingId === `enabled:${id}`,
    editing: pendingId === `edit:${id}`,
    deleting: pendingId === `delete:${id}`,
  };
}
