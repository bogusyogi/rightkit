import { useMemo, useState } from "react";
import { useWaitingSessionIds } from "@rightkit/agent-ui-core/hooks/useWaitingSessionIds";
import { groupSessionsByFolder } from "@rightkit/agent-ui-core/lib/sessionGroups";
import { encodeSessionShareCode } from "@rightkit/agent-ui-core/lib/sessionShareCode";
import type { SessionShareGraph, SessionShareStatus } from "@rightkit/agent-ui-core/lib/sessionShareCode";
import { sessionDisplayTitle } from "@rightkit/agent-ui-core/lib/sessionTitle";
import type { SessionRow } from "@rightkit/agent-ui-core/lib/types";
import { attentionStateForSession } from "@rightkit/agent-ui-core/state/sessionAttentionStore";
import { useProjectSessionRows } from "./sessionListRows.js";

export interface SidebarSessionsOptions {
  sessions: SessionRow[];
  selectedId: string | null;
  search: string;
  waitingOnly: boolean;
  noFolderLabel: string;
  limit: number;
  moreLabel: (hiddenCount: number) => string;
  onNewSessionIn?: (path: string) => void;
  onDelete: (id: string) => void;
}

/** Session sidebar behaviour: folder grouping, rows for the virtual list, share-code copy and the delete confirmation. */
export function useSidebarSessions({
  sessions,
  selectedId,
  search,
  waitingOnly,
  noFolderLabel,
  limit,
  moreLabel,
  onNewSessionIn,
  onDelete,
}: SidebarSessionsOptions) {
  const waitingIds = useWaitingSessionIds(sessions);
  const waitingSet = useMemo(() => new Set(waitingIds), [waitingIds]);
  const groups = useMemo(
    () =>
      groupSessionsByFolder(
        waitingOnly ? sessions.filter((session) => waitingSet.has(session.id)) : sessions,
        noFolderLabel,
      ),
    [sessions, waitingOnly, waitingSet, noFolderLabel],
  );
  const totalCount = groups.reduce((sum, group) => sum + group.rows.length, 0);
  const virtualRows = useProjectSessionRows({
    groups,
    waitingSet,
    selectedId,
    showEverything: Boolean(search.trim()),
    limit,
    moreLabel,
    onNewSessionIn,
  });

  const [shareStatus, setShareStatus] = useState<"idle" | "copied" | "failed">("idle");

  async function copySessionShareCode() {
    const graph: SessionShareGraph = {
      clusters: [],
      edges: [],
      nodes: sessions.map((row) => {
        const attention = attentionStateForSession(row.id, row.status);
        const status: SessionShareStatus = attention === "draft" ? "idle" : attention;
        return {
          id: row.id,
          label: sessionDisplayTitle(row),
          category: row.workspaceRoot.split(/[\\/]/).filter(Boolean).at(-1) || "workspace",
          model: row.model,
          status,
          timestamp: Date.parse(row.updatedAt) || null,
        };
      }),
      stats: {},
    };
    try {
      const code = await encodeSessionShareCode(graph);
      await navigator.clipboard.writeText(code);
      setShareStatus("copied");
    } catch {
      setShareStatus("failed");
    }
  }

  const [pendingDelete, setPendingDelete] = useState<{ id: string; title: string } | null>(null);
  const confirmDelete = () => {
    if (pendingDelete) onDelete(pendingDelete.id);
    setPendingDelete(null);
  };

  return {
    totalCount,
    virtualRows,
    shareStatus,
    copySessionShareCode,
    pendingDelete,
    setPendingDelete,
    confirmDelete,
  };
}

export function executionBackendSelection<W extends { backendId: string }, B extends { enabled: boolean }>(
  registry: { defaultBackend?: string | null; backends?: readonly B[] } | null | undefined,
  requested: string | null | undefined,
  workspaces: readonly W[],
) {
  const defaultBackend = registry?.defaultBackend ?? "local";
  const selectedBackend = requested || defaultBackend;
  return {
    defaultBackend,
    selectedBackend,
    enabledBackends: (registry?.backends ?? []).filter((backend) => backend.enabled),
    matchingExecutionWorkspaces: workspaces.filter((workspace) => workspace.backendId === selectedBackend),
  };
}

/** Changing the backend drops the chosen workspace, because a workspace belongs to one backend. */
export function withExecutionBackend<C extends { executionBackend: string; executionWorkspaceId: string }>(
  controls: C,
  executionBackend: string,
): C {
  return { ...controls, executionBackend, executionWorkspaceId: "" };
}
