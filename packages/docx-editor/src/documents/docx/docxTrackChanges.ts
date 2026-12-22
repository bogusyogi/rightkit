import type { EditorView } from "prosemirror-view";
import {
  acceptAllChanges,
  acceptChangeById,
  rejectAllChanges,
  rejectChangeById,
} from "@eigenpal/docx-editor-core/prosemirror/commands";
import { extractTrackedChanges } from "@eigenpal/docx-editor-core/prosemirror/utils/extractTrackedChanges";
import type { TrackedChangeEntry } from "@eigenpal/docx-editor-core/utils/comments";

/** Editing writes directly; suggesting turns every edit into a tracked change. Read mode is not
 *  an edit mode: the pane is switched to it from outside. */
export type DocxEditMode = "editing" | "suggesting";

/** Upper bound on tracked changes listed in the panel; a heavily edited file stays responsive. */
export const MAX_LISTED_CHANGES = 500;

export interface TrackedChangeList {
  /** The first MAX_LISTED_CHANGES entries, in document order. */
  entries: TrackedChangeEntry[];
  /** Every tracked change in the document, so the panel can say when it truncated the list. */
  total: number;
}

export function listTrackedChanges(view: EditorView): TrackedChangeList {
  const all = extractTrackedChanges(view.state).entries;
  return { entries: all.slice(0, MAX_LISTED_CHANGES), total: all.length };
}

/** Every w:id that belongs to one logical change. A replacement carries a second id for its
 *  insertion half, and foreign documents can coalesce several ids into one card. */
export function revisionIdsFor(entry: TrackedChangeEntry): number[] {
  const ids = [entry.revisionId];
  if (entry.insertionRevisionId !== undefined) ids.push(entry.insertionRevisionId);
  for (const id of entry.coalescedRevisionIds ?? []) ids.push(id);
  return [...new Set(ids)];
}

// Each by-id command dispatches its own transaction, so the state is read again for every id.
function applyToIds(
  view: EditorView,
  ids: readonly number[],
  command: (id: number) => ReturnType<typeof acceptChangeById>,
): boolean {
  let changed = false;
  for (const id of ids) {
    if (command(id)(view.state, view.dispatch)) changed = true;
  }
  return changed;
}

/** Accept every site of one tracked change. Returns false when none of its ids is left. */
export function acceptTrackedChange(view: EditorView, entry: TrackedChangeEntry): boolean {
  return applyToIds(view, revisionIdsFor(entry), acceptChangeById);
}

/** Reject every site of one tracked change. Returns false when none of its ids is left. */
export function rejectTrackedChange(view: EditorView, entry: TrackedChangeEntry): boolean {
  return applyToIds(view, revisionIdsFor(entry), rejectChangeById);
}

export function acceptAllTrackedChanges(view: EditorView): boolean {
  return acceptAllChanges()(view.state, view.dispatch);
}

export function rejectAllTrackedChanges(view: EditorView): boolean {
  return rejectAllChanges()(view.state, view.dispatch);
}

/** Plain-English label for each revision shape the core extractor reports. */
export const TRACKED_CHANGE_LABELS: Record<TrackedChangeEntry["type"], string> = {
  insertion: "Inserted text",
  deletion: "Deleted text",
  replacement: "Replaced text",
  paragraphMarkInsertion: "Inserted paragraph break",
  paragraphMarkDeletion: "Deleted paragraph break",
  paragraphPropertiesChanged: "Paragraph formatting",
  rowInserted: "Inserted table row",
  rowDeleted: "Deleted table row",
  rowPropertiesChanged: "Table row formatting",
  cellInserted: "Inserted table cell",
  cellDeleted: "Deleted table cell",
  cellMerged: "Merged table cells",
  cellPropertiesChanged: "Table cell formatting",
  tableInserted: "Inserted table",
  tableDeleted: "Deleted table",
  tablePropertiesChanged: "Table formatting",
};
