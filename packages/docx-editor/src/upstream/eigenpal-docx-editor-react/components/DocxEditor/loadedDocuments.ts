import type { Document } from '@eigenpal/docx-editor-core/types/document';

// Documents that were loaded and that the editor has not taken yet. Two files can carry the same dates and title, or
// none, so those cannot tell a new file from the open one coming back after an edit.
const loaded = new WeakSet<Document>();

export const markLoaded = (doc: Document): void => {
  loaded.add(doc);
};

/** True once for each load of `doc`. */
export const takeLoaded = (doc: Document | null): boolean => doc !== null && loaded.delete(doc);
