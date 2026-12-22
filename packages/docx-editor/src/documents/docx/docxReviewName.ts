/** Name written on comments and tracked changes made in this pane. */
export const DEFAULT_REVIEW_NAME = "Reviewer";

/** Longest name kept, in characters (code points, so an emoji counts once). */
export const MAX_REVIEW_NAME_CHARS = 80;

// Kept in the app's own local storage under a key this package owns. Nothing about the name leaves
// the machine: it is written into the document only when the reviewer makes a change.
const STORAGE_KEY = "rightkit.docx-editor.review-name";

/** Trim and bound a typed name. Returns "" for a blank name. */
export function boundReviewName(raw: string): string {
  return Array.from(raw.trim()).slice(0, MAX_REVIEW_NAME_CHARS).join("");
}

/** The name actually written into the document: the typed name, or the default when blank. */
export function effectiveReviewName(raw: string): string {
  return boundReviewName(raw) || DEFAULT_REVIEW_NAME;
}

/** The last name saved on this machine, or "" when none is saved or storage is unavailable. */
export function loadReviewName(): string {
  try {
    return boundReviewName(globalThis.localStorage?.getItem(STORAGE_KEY) ?? "");
  } catch {
    return "";
  }
}

/** Save the name. Returns false when the local storage refuses the write; the caller says so. */
export function saveReviewName(raw: string): boolean {
  try {
    const store = globalThis.localStorage;
    if (!store) return false;
    store.setItem(STORAGE_KEY, boundReviewName(raw));
    return true;
  } catch {
    return false;
  }
}
