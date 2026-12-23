import { useCallback, type KeyboardEvent } from "react";

import type { ReferenceObject } from "@rightkit/agent-ui-core/lib/types/references";

export type ReferenceChipAction = "open" | "reveal" | "copy_path" | "preview";

export function useReferenceChip(
  reference: ReferenceObject,
  onRemove?: (id: string) => void,
  onAction?: (id: string, action: ReferenceChipAction) => void,
) {
  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLElement>) => {
      if ((event.key === "Backspace" || event.key === "Delete") && onRemove) {
        event.preventDefault();
        onRemove(reference.id);
      } else if (event.key === "Enter" && onAction) {
        event.preventDefault();
        onAction(reference.id, "open");
      }
    },
    [onRemove, onAction, reference.id],
  );

  const handleAction = useCallback(
    (action: ReferenceChipAction) => () => {
      if (onAction) onAction(reference.id, action);
    },
    [onAction, reference.id],
  );

  return {
    handleKeyDown,
    handleAction,
    label: reference.filename ?? reference.destination,
    supportsOpen: (reference.actions ?? []).includes("open"),
    supportsPreview: (reference.actions ?? []).includes("preview"),
  } as const;
}
