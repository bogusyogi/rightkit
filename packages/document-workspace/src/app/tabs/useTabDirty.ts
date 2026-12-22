import { useEffect, useState } from "react";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";

/** Live dirty state for a tab: the caller's hint OR the subscribed per-document dirty signal. */
export function useTabDirty(
  doc: LoadedDocument,
  dirtyHint: boolean,
  isDirty: (doc: LoadedDocument) => boolean,
  subscribeDirty: (path: string, cb: () => void) => () => void,
) {
  const [observedDirty, setObservedDirty] = useState(() => isDirty(doc));
  // PDF, Word and image edits reach here only through the hint, so a change of it reads the state again.
  // biome-ignore lint/correctness/useExhaustiveDependencies: dirtyHint is the signal, not an input
  useEffect(() => {
    const sync = () => setObservedDirty(isDirty(doc));
    sync();
    return subscribeDirty(doc.path, sync);
  }, [doc, dirtyHint, isDirty, subscribeDirty]);
  return dirtyHint || observedDirty;
}
