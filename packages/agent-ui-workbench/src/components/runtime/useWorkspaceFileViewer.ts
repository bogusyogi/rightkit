import { useCallback, useMemo } from "react";
import type { ChangeEvent } from "react";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";
import { useEditorBuffer, type EditorBufferStatus } from "@rightkit/agent-ui-hooks/hooks/useEditorBuffer";
import type { WorkspaceFileSaveOutcome } from "@rightkit/agent-ui-core/lib/types/workspace-files";

export interface UseWorkspaceFileViewerOptions {
  config: DaemonConfig | null;
  workspaceRoot: string;
  path: string;
  /** Stable editor-tab identity. The buffer uses root + NUL + path when omitted. */
  bufferId?: string;
  /** A remote-edit reload token, bumped by the workspace watcher. */
  reloadToken?: number;
  onSaved?: (outcome: WorkspaceFileSaveOutcome) => void;
  onResolvedConflict?: (choice: "re-read" | "kept-local") => void;
}

/**
 * A ready buffer may be saved, and one whose save failed may be saved again. A stale one, or one whose
 * read failed, would overwrite the file with old text.
 */
export function workspaceFileActions(buffer: {
  status: EditorBufferStatus;
  dirty: boolean;
  loading: boolean;
  saveFailed?: boolean;
}) {
  const canRevert = buffer.dirty && !buffer.loading;
  return { canRevert, canSave: canRevert && (buffer.status === "ready" || buffer.saveFailed === true) };
}

/** The editor buffer and the explicit conflict choices behind a workspace file viewer. */
export function useWorkspaceFileViewer({
  config,
  workspaceRoot,
  path,
  bufferId,
  reloadToken = 0,
  onSaved,
  onResolvedConflict,
}: UseWorkspaceFileViewerOptions) {
  const {
    status,
    response,
    remoteConflict,
    reason,
    content,
    dirty,
    loading,
    saveFailed,
    setContent,
    save,
    revert,
    reloadExternal,
    keepLocal,
  } = useEditorBuffer({
    config,
    bufferId,
    workspaceRoot,
    path,
    reloadToken,
  });

  const handleChange = useCallback(
    (event: ChangeEvent<HTMLTextAreaElement>) => setContent(event.target.value),
    [setContent],
  );

  const { canRevert, canSave } = workspaceFileActions({ status, dirty, loading, saveFailed });

  const handleSave = useCallback(async () => {
    if (!canSave) return;
    const outcome = await save();
    onSaved?.(outcome);
  }, [canSave, onSaved, save]);

  const handleReread = useCallback(async () => {
    const hadConflict = Boolean(remoteConflict);
    await reloadExternal();
    if (hadConflict) onResolvedConflict?.("re-read");
  }, [onResolvedConflict, reloadExternal, remoteConflict]);

  const handleKeepLocal = useCallback(() => {
    keepLocal();
    onResolvedConflict?.("kept-local");
  }, [keepLocal, onResolvedConflict]);

  const showConflict = Boolean(remoteConflict) || status === "stale";

  const statusLabel = useMemo(() => {
    switch (status) {
      case "idle":
        return "Not loaded";
      case "loading":
        return "Loading…";
      case "ready":
        return dirty ? "Modified" : "Saved";
      case "stale":
        return "Stale buffer — choice required";
      case "unsupported":
        return response?.kind === "binary"
          ? "Binary file (preview disabled)"
          : response?.kind === "tooLarge"
            ? "File too large to preview"
            : response?.kind === "directory"
              ? "Directory"
              : "Unsupported";
      case "error":
        return reason ?? "Failed to read";
      default:
        return "—";
    }
  }, [dirty, reason, response?.kind, status]);

  // What stands in place of the plain editor.
  const notice: "binary" | "tooLarge" | "conflict" | null =
    status === "unsupported" && response?.kind === "binary"
      ? "binary"
      : status === "unsupported" && response?.kind === "tooLarge"
        ? "tooLarge"
        : showConflict
          ? "conflict"
          : null;
  return {
    notice,
    statusLabel,
    status,
    response,
    remoteConflict,
    reason,
    content,
    dirty,
    loading,
    canRevert,
    canSave,
    revert,
    showConflict,
    handleChange,
    handleSave,
    handleReread,
    handleKeepLocal,
  };
}
