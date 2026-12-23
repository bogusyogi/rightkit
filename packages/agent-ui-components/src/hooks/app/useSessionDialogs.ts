import { useState } from "react";

export interface SessionDialogActions {
  renameSession: (id: string, title: string) => void;
  archiveSession: (id: string, title: string) => void;
  deleteSelectedSession: (id: string) => void;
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
  return {
    renameTarget,
    sessionConfirm,
    requestRename: () => {
      if (selected) setRenameTarget({ id: selected.id, title: selected.title });
    },
    requestConfirm: (action: "archive" | "delete") => {
      if (selected) setSessionConfirm({ action, id: selected.id, title: selected.title });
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
