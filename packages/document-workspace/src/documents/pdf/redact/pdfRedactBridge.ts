// Native calls for redaction. `prepareRedactionSave` applies the areas in the host, checks the result
// with `verify_redacted_against` and stages it; the save goes through the shared `commitPdfSave`. After the
// write, `verifyRedactedFile` reads the saved file back and checks it again. Either check failing
// means the save is not reported as a redaction.

import { inTauri, nativeIpc } from "@rightkit/document-core/state/tauriBridge";
import type { PdfStagedSave } from "../forms/pdfStagedSave.js";
import type { RedactAreaInput } from "./pdfRedactModel.js";

/** Mirrors `RedactReport` in `redact.rs` (serde camelCase). */
export interface PdfRedactReport {
  pages: number[];
  glyphsRemoved: number;
  imagesRemoved: number;
  pathsRemoved: number;
  unsupportedRemoved: number;
  annotationsRemoved: number;
  hiddenTextEntriesRemoved: number;
  /** Names of the hidden-information entries removed from the document (metadata, thumbnails). */
  sanitized: string[];
}

export interface PdfRedactStaged extends PdfStagedSave {
  report: PdfRedactReport;
}

function requireNative(command: string): void {
  if (!inTauri()) {
    throw { code: "unsupported_outside_tauri", message: `${command} requires the native app` };
  }
}

/** Applies the areas to the file's current bytes (which hash to `expectedSourceSha256`), verifies
 *  the result, and stages it. Nothing is written to disk until the token is committed. */
export async function prepareRedactionSave(
  path: string,
  expectedSourceSha256: string,
  areas: readonly RedactAreaInput[],
): Promise<PdfRedactStaged> {
  requireNative("pdf_redact_prepare_save");
  return nativeIpc.invoke<PdfRedactStaged>("pdf_redact_prepare_save", {
    request: { sourcePath: path, expectedSourceSha256, areas: [...areas] },
  });
}

/** Reads the saved file back and checks that no content remains under any area. Resolves when the
 *  check passes; rejects with the host's message when it does not. */
export async function verifyRedactedFile(
  path: string,
  areas: readonly RedactAreaInput[],
): Promise<void> {
  requireNative("pdf_redact_verify_file");
  await nativeIpc.invoke<null>("pdf_redact_verify_file", { path, areas: [...areas] });
}
