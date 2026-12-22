// Native calls for the searchable PDF. `prepareSearchableSave` writes the recognised lines as an
// invisible text layer in the host, reads the result back and stages it. The save goes through the
// shared `commitPdfSave`, the same path as every other PDF save.

import { inTauri, nativeIpc } from "@rightkit/document-core/state/tauriBridge";
import type { PdfStagedSave } from "../forms/pdfStagedSave.js";
import { commitPdfSave } from "../pdfBridge.js";
import type { PdfCommitResult } from "../pdfEditModel.js";
import type { SearchablePageInput } from "./pdfSearchableModel.js";

/** Mirrors `SearchableReport` in `host/searchable_layer.rs` (serde camelCase). */
export interface PdfSearchableReport {
  pages: number[];
  linesWritten: number;
  linesSkipped: Array<{ page: number; line: number; reason: string }>;
}

export interface PdfSearchableStaged extends PdfStagedSave {
  report: PdfSearchableReport;
}

function requireNative(command: string): void {
  if (!inTauri()) {
    throw { code: "unsupported_outside_tauri", message: `${command} requires the native app` };
  }
}

/** Writes the lines as an invisible layer over `path`'s pages and stages the result. */
export async function prepareSearchableSave(
  path: string,
  expectedSourceSha256: string,
  pages: readonly SearchablePageInput[],
): Promise<PdfSearchableStaged> {
  requireNative("pdf_searchable_prepare_save");
  return nativeIpc.invoke<PdfSearchableStaged>("pdf_searchable_prepare_save", {
    request: { sourcePath: path, expectedSourceSha256, pages: [...pages] },
  });
}

/** Writes a staged searchable file to its source path. */
export function saveStagedSearchablePdf(token: string): Promise<PdfCommitResult> {
  return commitPdfSave(token);
}
