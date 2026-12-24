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
    submitRename: (title: string) => {
      if (renameTarget) actions.renameSession(renameTarget.id, title);
      setRenameTarget(null);
    },
    cancelConfirm: () => setSessionConfirm(null),
    confirm: () => {
      if (sessionConfirm?.action === "delete") {
        actions.deleteSelectedSession(sessionConfirm.id);
      } else if (sessionConfirm?.action === "archive") {
        actions.archiveSession(sessionConfirm.id, sessionConfirm.title);
      }
      setSessionConfirm(null);
    },
  };
}
