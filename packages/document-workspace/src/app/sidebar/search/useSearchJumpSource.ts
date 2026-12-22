// Switches the active document to Source for a folder-search jump that asks for it (Markdown,
// HTML, MDX). The app mounts this once, where it owns the active document and its view change.
// It only peeks at the jump; the editor still consumes it. The switch happens once per jump.

import { useEffect } from "react";
import type { ViewMode } from "@rightkit/document-core/documents/types";
import {
  markPendingSearchJumpSourceRequested,
  peekPendingSearchJump,
  sameDisplayPath,
  subscribePendingSearchJump,
} from "./pendingSearchJump.js";

export function useSearchJumpSource(
  activePath: string | null,
  onChangeView: (view: ViewMode) => void,
): void {
  useEffect(() => {
    const check = () => {
      const jump = peekPendingSearchJump();
      if (!jump || jump.view !== "source" || jump.sourceRequested) return;
      if (activePath === null || !sameDisplayPath(jump.path, activePath)) return;
      markPendingSearchJumpSourceRequested();
      onChangeView("source");
    };
    check();
    return subscribePendingSearchJump(check);
  }, [activePath, onChangeView]);
}
