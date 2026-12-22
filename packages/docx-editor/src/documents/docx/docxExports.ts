// Edits made while a document is being exported or written are newer than the exported bytes. Each
// exported buffer carries the edit count it was made at, so a save clears the unsaved mark only when
// nothing was typed since.
const edits = new Map<string, number>();
const exportedAt = new WeakMap<ArrayBuffer, number>();
const discardedUpTo = new Map<string, number>();

export function noteDocxEdit(documentPath: string): void {
  edits.set(documentPath, docxEditCount(documentPath) + 1);
}

export function docxEditCount(documentPath: string): number {
  return edits.get(documentPath) ?? 0;
}

export function markDocxExport(buffer: ArrayBuffer, editCount: number): void {
  exportedAt.set(buffer, editCount);
}

/** The user replaced the document with the version on disk: exports of the old content, including one
 *  still running, must not reach the file. */
export function discardDocxExports(documentPath: string): void {
  discardedUpTo.set(documentPath, docxEditCount(documentPath));
  noteDocxEdit(documentPath);
}

export function isDiscardedDocxExport(documentPath: string, buffer: ArrayBuffer): boolean {
  return (exportedAt.get(buffer) ?? 0) <= (discardedUpTo.get(documentPath) ?? -1);
}

export function isLatestDocxExport(documentPath: string, buffer: ArrayBuffer): boolean {
  return exportedAt.get(buffer) === docxEditCount(documentPath);
}
