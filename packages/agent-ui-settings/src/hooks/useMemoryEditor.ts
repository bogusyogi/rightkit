import { useEffect, useRef, useState } from "react";
import type { WorkspaceFileSaveOutcome } from "@rightkit/agent-ui-core/lib/types/workspace-files";
import type { useMemoryFiles } from "@rightkit/agent-ui-hooks/hooks/useMemoryFiles";

export interface MemoryEditorLabels {
  saved: string;
  stale: string;
  missing: string;
  workspaceChanged: string;
}

const DEFAULT_LABELS: MemoryEditorLabels = {
  saved: "Saved",
  stale: "File changed remotely. Re-read or keep your draft.",
  missing: "The file no longer exists.",
  workspaceChanged: "Workspace changed; local draft is preserved until you choose.",
};

function saveOutcomeMessage(outcome: WorkspaceFileSaveOutcome, labels: MemoryEditorLabels): string {
  switch (outcome.kind) {
    case "saved":
      return labels.saved;
    case "stale":
      return labels.stale;
    case "forbidden":
    case "unsupported":
      return outcome.reason;
    case "missing":
      return labels.missing;
  }
}

type MemoryFiles = ReturnType<typeof useMemoryFiles>;

export type MemoryEditorView =
  | { kind: "closed" }
  | { kind: "loading" }
  | { kind: "unavailable"; reason: string | null }
  | { kind: "missing" }
  | { kind: "unreadable"; reason: string | null }
  | { kind: "editor" };

/** What a memory editor can show: nothing without a connected workspace, a file only once one was read. */
export function memoryEditorView(
  connected: boolean,
  workspaceRoot: string,
  memory: Pick<MemoryFiles, "status" | "response" | "reason">,
): MemoryEditorView {
  if (!connected || !workspaceRoot.trim()) return { kind: "closed" };
  if (memory.status === "loading" || memory.status === "idle") return { kind: "loading" };
  const response = memory.response;
  if (!response) return { kind: "unavailable", reason: memory.reason ?? null };
  if (response.kind === "missing") return { kind: "missing" };
  if (response.kind !== "file") return { kind: "unreadable", reason: response.reason ?? null };
  return { kind: "editor" };
}

/** Save state, unsaved-draft protection and discard confirmation for a memory file editor. */
export function useMemoryEditor(
  memory: ReturnType<typeof useMemoryFiles>,
  workspaceRoot: string,
  labels: Partial<MemoryEditorLabels> = {},
) {
  const text = { ...DEFAULT_LABELS, ...labels };
  const [confirmLeave, setConfirmLeave] = useState(false);
  const [saveState, setSaveState] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const previousWorkspace = useRef(workspaceRoot);

  useEffect(() => {
    const beforeUnload = (event: BeforeUnloadEvent) => {
      if (!memory.dirty) return;
      event.preventDefault();
      event.returnValue = "";
    };
    window.addEventListener("beforeunload", beforeUnload);
    return () => window.removeEventListener("beforeunload", beforeUnload);
  }, [memory.dirty]);

  useEffect(() => {
    if (previousWorkspace.current !== workspaceRoot && memory.dirty) {
      setConfirmLeave(true);
      setSaveState(text.workspaceChanged);
    }
    previousWorkspace.current = workspaceRoot;
  }, [workspaceRoot, memory.dirty]);

  const save = async () => {
    setSaving(true);
    try {
      setSaveState(saveOutcomeMessage(await memory.save(), text));
    } finally {
      setSaving(false);
    }
  };

  const canSave = memory.dirty && !memory.workspaceMismatch && !saving;

  const askReRead = () => setConfirmLeave(true);
  const keepDraft = () => setConfirmLeave(false);
  /** Discards the local draft and reads the file again, once the person has said so. */
  const confirmReRead = () => {
    setConfirmLeave(false);
    void memory.reRead();
  };

  return { confirmLeave, askReRead, keepDraft, confirmReRead, saveState, saving, canSave, save };
}
