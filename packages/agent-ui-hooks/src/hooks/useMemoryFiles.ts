import { useCallback, useRef, useState } from "react";
import { useWorkspaceFile } from "./useWorkspaceFile.js";
import { keepLineEndings } from "@rightkit/agent-ui-core/state/editorBufferStore";
import type { DaemonConfig } from "@rightkit/agent-ui-core/lib/types/settings-plugins";

const MEMORY_PATH = "CLAUDE.md";

export function useMemoryFiles(config: DaemonConfig | null, workspaceRoot: string) {
  const [draft, setDraft] = useState<string | null>(null);
  const [draftWorkspaceRoot, setDraftWorkspaceRoot] = useState<string | null>(null);
  const draftRef = useRef<string | null>(null);
  const [reloadToken, setReloadToken] = useState(0);
  const file = useWorkspaceFile({
    config,
    workspaceRoot,
    path: MEMORY_PATH,
    reloadToken,
    // Also a draft that reads like the file again: the file may change under it.
    isDirty: () => draftRef.current !== null,
  });
  const content = draft ?? file.response?.content ?? "";
  const workspaceMismatch =
    draft !== null && draftWorkspaceRoot !== null && draftWorkspaceRoot !== workspaceRoot;
  const dirty = draft !== null && (workspaceMismatch || draft !== (file.response?.content ?? ""));

  const workspaceRef = useRef(workspaceRoot);
  workspaceRef.current = workspaceRoot;

  const edit = useCallback(
    (typed: string) => {
      const value = keepLineEndings(typed, file.response?.content ?? "");
      draftRef.current = value;
      setDraftWorkspaceRoot((current) => current ?? workspaceRoot);
      setDraft(value);
    },
    [file.response?.content, workspaceRoot],
  );
  const reRead = useCallback(async () => {
    draftRef.current = null;
    setDraft(null);
    setDraftWorkspaceRoot(null);
    await file.refresh();
  }, [file.refresh]);
  const keepLocal = useCallback(async () => {
    draftRef.current ??= file.response?.content ?? "";
    setDraft(draftRef.current);
    if (workspaceMismatch) return;
    await file.keepLocal();
  }, [file.keepLocal, file.response?.content, workspaceMismatch]);
  const save = useCallback(async () => {
    if (workspaceMismatch) {
      return {
        kind: "unsupported" as const,
        reason: "Draft belongs to another workspace. Switch back or re-read before saving.",
      };
    }
    // Text typed while the save runs stays a draft; only the text that was sent is done with.
    const typedSince = () => draftRef.current !== null && draftRef.current !== content;
    const outcome = await file.save(content);
    if (outcome.kind === "saved" && !typedSince()) {
      draftRef.current = null;
      setDraft(null);
      setDraftWorkspaceRoot(null);
      // Another folder was opened meanwhile; the draft had held back its file.
      if (workspaceRef.current !== workspaceRoot) setReloadToken((value) => value + 1);
    }
    return outcome;
  }, [content, file.save, workspaceMismatch, workspaceRoot]);

  const reload = useCallback(() => setReloadToken((value) => value + 1), []);

  return {
    ...file,
    path: MEMORY_PATH,
    content,
    dirty,
    draftWorkspaceRoot,
    workspaceMismatch,
    edit,
    reRead,
    keepLocal,
    save,
    reload,
  };
}

export { MEMORY_PATH };
