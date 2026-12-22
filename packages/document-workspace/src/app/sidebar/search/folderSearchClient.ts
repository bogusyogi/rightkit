// Native calls for folder search. The host registers two commands and one event:
//   folder_search_start { searchId, root, query, matchCase, wholeWord, pattern } -> void
//     (the UI picks searchId, so no batch can arrive before the UI knows it)
//   folder_search_cancel { searchId } -> void
//   event "folder-search-batch" payload { searchId, batch: FolderSearchBatch }
// Outside the desktop app there is no native search, so callers get a plain-language refusal.

import { isTauri } from "@rightkit/platform-ui";
import { invoke, nativeIpc } from "@rightkit/document-core/state/shellClient";
import type { FolderSearchBatch, FolderSearchOptions } from "./folderSearchModel.js";

export const FOLDER_SEARCH_BATCH_EVENT = "folder-search-batch";

export interface FolderSearchBatchEvent {
  searchId: number;
  batch: FolderSearchBatch;
}

export const FOLDER_SEARCH_UNAVAILABLE =
  "Folder search runs in the desktop app. Open the app to search this folder.";

export function folderSearchAvailable(): boolean {
  return isTauri();
}

/** Start a search tagged with `searchId`. Batches for it arrive as events; a rejection means it never started. */
export async function startFolderSearch(
  searchId: number,
  root: string,
  query: string,
  options: FolderSearchOptions,
): Promise<void> {
  if (!isTauri()) throw new Error(FOLDER_SEARCH_UNAVAILABLE);
  await invoke<void>("folder_search_start", {
    searchId,
    root,
    query,
    matchCase: options.matchCase,
    wholeWord: options.wholeWord,
    pattern: options.pattern,
  });
}

/** Ask a running search to stop. The host sends a final batch with end "cancelled". */
export async function cancelFolderSearch(searchId: number): Promise<void> {
  if (!isTauri()) return;
  await invoke<void>("folder_search_cancel", { searchId });
}

/** Listen for batches of every search. Resolves to the unlisten function. */
export async function listenFolderSearchBatches(
  onBatch: (event: FolderSearchBatchEvent) => void,
): Promise<() => void> {
  if (!isTauri()) return () => undefined;
  return nativeIpc.listen<FolderSearchBatchEvent>(FOLDER_SEARCH_BATCH_EVENT, (event) => {
    onBatch(event.payload);
  });
}
