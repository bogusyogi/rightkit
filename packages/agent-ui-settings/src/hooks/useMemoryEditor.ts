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

  return { confirmLeave, setConfirmLeave, saveState, saving, save };
}
