import { useState } from "react";
import type { ToolsetProfile } from "@rightkit/agent-ui-core/lib/types";

export interface ToolsetDraft {
  id: string;
  name: string;
  description: string;
  allowedTools: string;
  disallowedTools: string;
  readOnly: boolean;
  defaultBehavioralSkills: string;
}

export function toolsetDraftFromProfile(toolset: ToolsetProfile): ToolsetDraft {
  return {
    id: toolset.id,
    name: toolset.name,
    description: toolset.description,
    allowedTools: toolset.allowedTools.join(", "),
    disallowedTools: toolset.disallowedTools.join(", "),
    readOnly: toolset.readOnly,
    defaultBehavioralSkills: toolset.defaultBehavioralSkills.join(", "),
  };
}

export function useToolsetDeletion(configured: ToolsetProfile[], onDelete: (id: string) => void) {
  const [pendingDelete, setPendingDelete] = useState<ToolsetProfile | null>(null);
  return {
    pendingDelete,
    requestDelete: (id: string) => {
      const toolset = configured.find((t) => t.id === id);
      if (toolset) setPendingDelete(toolset);
    },
    cancelDelete: () => setPendingDelete(null),
    confirmDelete: () => {
      if (pendingDelete) onDelete(pendingDelete.id);
      setPendingDelete(null);
    },
  };
}

/** The key held while a toolset is deleted. */
export function toolsetDeleteKey(id: string): string {
  return `delete:${id}`;
}

export function isToolsetDeleting(pendingId: string | null, id: string): boolean {
  return pendingId === toolsetDeleteKey(id);
}

export function canSaveToolset(draft: { id: string }, pendingId: string | null): boolean {
  return pendingId !== "save" && Boolean(draft.id.trim());
}
