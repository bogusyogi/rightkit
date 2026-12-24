import { useState } from "react";

export interface SessionDialogActions {
  renameSession: (id: string, title: string) => void;
  archiveSession: (id: string, title: string) => void;
  deleteSelectedSession: (id: string) => void;
  forkSelectedSession?: () => void;
}

export type SessionMenuAction =
  | "digest"
  | "export-markdown"
  | "export-json"
  | "rename"
  | "fork"
  | "archive"
  | "delete";

/** The session's own actions that its menu reaches without a confirmation. */
export interface SessionMenuHost {
  onRefreshAwaySummary: () => void;
  onExportSessionMarkdown: () => void;
  onExportSessionJson: () => void;
}

/** Renames the session the prompt was opened for, then closes it. With no target it only closes. */
export function submitSessionRename(
  target: { id: string } | null,
  title: string,
  actions: Pick<SessionDialogActions, "renameSession">,
  close: () => void,
) {
  if (target) actions.renameSession(target.id, title);
  close();
}

/** Carries out the confirmed archive or delete on the session that was asked about, then closes. */
export function runSessionConfirm(
  pending: { action: "archive" | "delete"; id: string; title: string } | null,
  actions: Pick<SessionDialogActions, "archiveSession" | "deleteSelectedSession">,
  close: () => void,
) {
  if (pending?.action === "delete") {
    actions.deleteSelectedSession(pending.id);
  } else if (pending?.action === "archive") {
    actions.archiveSession(pending.id, pending.title);
  }
  close();
}

/** The rename and archive/delete confirmations for the selected session. The host draws them. */
export function useSessionDialogs(
  selected: { id: string; title: string } | null | undefined,
  actions: SessionDialogActions,
) {
  const [renameTarget, setRenameTarget] = useState<{ id: string; title: string } | null>(null);
  const [sessionConfirm, setSessionConfirm] = useState<{
    action: "archive" | "delete";
    id: string;
    title: string;
  } | null>(null);
  const requestRename = () => {
    if (selected) setRenameTarget({ id: selected.id, title: selected.title });
  };
  const requestConfirm = (action: "archive" | "delete") => {
    if (selected) setSessionConfirm({ action, id: selected.id, title: selected.title });
  };
  return {
    renameTarget,
    sessionConfirm,
    requestRename,
    requestConfirm,
    runMenuAction: (action: SessionMenuAction, host: SessionMenuHost) => {
      switch (action) {
        case "digest":
          host.onRefreshAwaySummary();
          break;
        case "export-markdown":
          host.onExportSessionMarkdown();
          break;
        case "export-json":
          host.onExportSessionJson();
          break;
        case "rename":
          requestRename();
          break;
        case "fork":
          actions.forkSelectedSession?.();
          break;
        case "archive":
        case "delete":
          requestConfirm(action);
          break;
      }
    },
    cancelRename: () => setRenameTarget(null),
    submitRename: (title: string) => submitSessionRename(renameTarget, title, actions, () => setRenameTarget(null)),
    cancelConfirm: () => setSessionConfirm(null),
    confirm: () => runSessionConfirm(sessionConfirm, actions, () => setSessionConfirm(null)),
  };
}
