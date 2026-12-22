import { capabilitiesFor } from "../../documents/capabilities.js";
import {
  isUntitled,
  type LoadedDocument,
  type ReadEditMode,
} from "@rightkit/document-core/documents/types";

/** Documents the user has switched to editing (true) or back to reading (false), by tab. */
export type EditingTabs = Readonly<Record<string, boolean>>;

/** The tab key survives Save As, so a document stays in its mode when its path changes. */
export function editingKey(doc: Pick<LoadedDocument, "path" | "tabKey">): string {
  return doc.tabKey ?? doc.path;
}

/** Files open for reading; a new, unnamed document opens ready to type. Formats that cannot edit
 *  (web previews) always read. */
export function effectiveReadEdit(
  doc: Pick<LoadedDocument, "format" | "path" | "tabKey">,
  editing: EditingTabs,
): ReadEditMode {
  if (!capabilitiesFor(doc.format).canEdit) return "read";
  return (editing[editingKey(doc)] ?? isUntitled(doc.path)) ? "edit" : "read";
}
