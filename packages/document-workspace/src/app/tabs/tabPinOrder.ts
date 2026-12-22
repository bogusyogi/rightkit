import type { LoadedDocument } from "@rightkit/document-core/documents/types";

/**
 * Pinned tabs first, every group keeping its own relative order. Returns the input array itself when it
 * is already in that order, so a React state updater can return it and skip the re-render.
 */
export function pinnedFirst(
  docs: LoadedDocument[],
  pinned: ReadonlySet<string>,
): LoadedDocument[] {
  if (pinned.size === 0) return docs;
  const pinnedDocs: LoadedDocument[] = [];
  const restDocs: LoadedDocument[] = [];
  for (const doc of docs) (pinned.has(doc.path) ? pinnedDocs : restDocs).push(doc);
  const next = [...pinnedDocs, ...restDocs];
  return next.every((doc, i) => doc === docs[i]) ? docs : next;
}
