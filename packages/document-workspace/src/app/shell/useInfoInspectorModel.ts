import type { RefObject } from "react";
import type { LoadedDocument } from "@rightkit/document-core/documents/types";
import { useDismiss } from "@rightkit/platform-ui/headless";
import { isLocalFileDoc } from "../sidebar/SidebarPathUtils.js";
import { useEditText } from "../useEditText.js";

// The only surfaces with a live text buffer.
const COUNT_FORMATS = new Set<LoadedDocument["format"]>(["md", "mdx", "txt", "html", "unknown"]);

/** Whether the inspector shows word and character counts for this format. */
export function hasLiveCounts(format: LoadedDocument["format"]): boolean {
  return COUNT_FORMATS.has(format);
}

// "Location" means the real filesystem path for file docs and the URL for web previews; untitled
// drafts have only an internal pseudo-path, so the row is omitted for them.
export function documentLocation(doc: LoadedDocument): string | null {
  return doc.format === "web" ? (doc.web?.url ?? null) : isLocalFileDoc(doc) ? doc.path : null;
}

/** Word, character and reading-time figures for a text. */
export function documentCounts(text: string): {
  words: number;
  characters: number;
  readingMinutes: number;
} {
  const trimmed = text.trim();
  const words = trimmed ? trimmed.split(/\s+/).length : 0;
  const mins = words ? Math.max(1, Math.round(words / 230)) : 0;
  return { words, characters: text.length, readingMinutes: mins };
}

/** Live word/character counts — from the live edit subscription, so the inspector updates
 *  per keystroke without re-rendering the App shell. */
export function useLiveDocumentCounts(
  doc: LoadedDocument,
  subscribeEdits: (path: string, cb: () => void) => () => void,
  getEditSnapshot: (path: string) => string | undefined,
) {
  const liveText = useEditText(subscribeEdits, getEditSnapshot, doc.path) ?? doc.content;
  return documentCounts(liveText);
}

/** Inspector state: the location, the file facts it shows, and Escape-to-close. */
export function useInfoInspectorModel({
  doc,
  panelRef,
  onClose,
}: {
  doc: LoadedDocument;
  panelRef: RefObject<HTMLElement | null>;
  onClose: () => void;
}) {
  // Escape inside the panel closes it (bubble phase on the panel; stops propagation, as before).
  useDismiss(onClose, {
    escapeTarget: panelRef,
    outside: false,
    preventDefault: false,
    imeGuard: false,
  });
  const fingerprint = doc.fingerprint;
  return {
    isWeb: doc.format === "web",
    isImage: doc.format === "image",
    countsVisible: hasLiveCounts(doc.format),
    location: documentLocation(doc),
    sizeBytes: fingerprint?.size ? fingerprint.size : null,
    modifiedMs: fingerprint?.mtimeMs && fingerprint.mtimeMs > 0 ? fingerprint.mtimeMs : null,
  };
}
